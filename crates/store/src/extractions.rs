//! Layer 2 extractions: the notes `lifefs-extraction` derived from a meeting's transcript.
//! Append-only. The notes stay a JSON document here; `lifefs-extraction` owns their shape.

use jiff::Timestamp;
use lifefs_core::{InputRevision, MeetingId, TranscriptSha256};

use crate::{Error, Result, Store, clock};

/// What one extraction run produced, as stored.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtractionBody {
    /// The checked notes and every quote's verdict.
    Complete(serde_json::Value),
    /// No notes; the code says why, such as `truncated`.
    Partial { failure_code: String },
    /// The transcript had no spoken line.
    Empty,
}

/// One extraction run to record.
#[derive(Debug, Clone)]
pub struct NewExtraction {
    pub meeting_id: MeetingId,
    pub input_revision: InputRevision,
    /// SHA-256 of the transcript the run read. A rerun can replace the transcript of
    /// `input_revision`, so only this says which transcript the citations index.
    pub transcript_sha256: TranscriptSha256,
    pub prompt_version: String,
    /// The `AgentRunner` kind, such as `claude-code`.
    pub runner: String,
    pub model: String,
    pub repair_turns: u8,
    pub body: ExtractionBody,
}

/// A recorded extraction run.
#[derive(Debug, Clone)]
pub struct ExtractionRecord {
    pub id: i64,
    pub meeting_id: MeetingId,
    pub input_revision: InputRevision,
    pub prompt_version: String,
    pub runner: String,
    pub model: String,
    pub repair_turns: u8,
    pub recorded_at: Timestamp,
    pub body: ExtractionBody,
}

impl Store {
    /// Records one extraction run and returns its row id.
    ///
    /// # Errors
    /// Returns [`Error::MeetingNotFound`] when the meeting does not exist, and
    /// [`Error::Database`] when the write fails.
    pub async fn add_extraction(&self, new: &NewExtraction) -> Result<i64> {
        let (status, extraction, failure_code) = match &new.body {
            ExtractionBody::Complete(extraction) => ("complete", Some(extraction), None),
            ExtractionBody::Partial { failure_code } => {
                ("partial", None, Some(failure_code.as_str()))
            }
            ExtractionBody::Empty => ("empty", None, None),
        };
        let inserted = sqlx::query_scalar!(
            "INSERT INTO extractions (meeting_id, input_revision, transcript_sha256, prompt_version,
                                      runner, model, repair_turns, status, extraction,
                                      failure_code)
             SELECT id, $2, $3, $4, $5, $6, $7, $8, $9, $10 FROM meetings WHERE id = $1
             RETURNING id",
            new.meeting_id.as_uuid(),
            new.input_revision.as_i64(),
            new.transcript_sha256.as_bytes().as_slice(),
            new.prompt_version,
            new.runner,
            new.model,
            i16::from(new.repair_turns),
            status,
            extraction,
            failure_code,
        )
        .fetch_optional(&self.pool)
        .await?;
        inserted.ok_or(Error::MeetingNotFound(new.meeting_id))
    }

    /// The newest extraction run of a meeting, or `None` when it has none.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn latest_extraction(&self, meeting: MeetingId) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT id, meeting_id, input_revision, prompt_version, runner, model, repair_turns,
                    status, extraction, failure_code, recorded_at
             FROM extractions WHERE meeting_id = $1 ORDER BY id DESC LIMIT 1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }

    /// The newest complete extraction of a meeting that read a transcript with
    /// `transcript_sha256`, on any input revision. A later failed or empty run does not hide it.
    /// A run recorded before runs kept their transcript's hash never matches.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn latest_complete_extraction(
        &self,
        meeting: MeetingId,
        transcript_sha256: &TranscriptSha256,
    ) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT extractions.id, extractions.meeting_id, extractions.input_revision,
                    extractions.prompt_version, extractions.runner, extractions.model,
                    extractions.repair_turns, extractions.status, extractions.extraction,
                    extractions.failure_code, extractions.recorded_at
             FROM extractions
             WHERE extractions.meeting_id = $1 AND extractions.status = 'complete'
               AND extractions.transcript_sha256 = $2
             ORDER BY extractions.id DESC LIMIT 1",
            meeting.as_uuid(),
            transcript_sha256.as_bytes().as_slice(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }

    /// The newest complete extraction of a meeting recorded before runs kept their transcript's
    /// hash, whose input revision's transcript now has `transcript_sha256`. The run may have read
    /// an older transcript of that revision, so its notes stand in a note only until a run on
    /// `transcript_sha256` lands. The pipeline sweep queues that run.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn unhashed_complete_extraction(
        &self,
        meeting: MeetingId,
        transcript_sha256: &TranscriptSha256,
    ) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT extractions.id, extractions.meeting_id, extractions.input_revision,
                    extractions.prompt_version, extractions.runner, extractions.model,
                    extractions.repair_turns, extractions.status, extractions.extraction,
                    extractions.failure_code, extractions.recorded_at
             FROM extractions
             JOIN meeting_transcripts AS transcript
               ON transcript.meeting_id = extractions.meeting_id
              AND transcript.input_revision = extractions.input_revision
             WHERE extractions.meeting_id = $1 AND extractions.status = 'complete'
               AND extractions.transcript_sha256 IS NULL
               AND transcript.transcript_sha256 = $2
             ORDER BY extractions.id DESC LIMIT 1",
            meeting.as_uuid(),
            transcript_sha256.as_bytes().as_slice(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }

    /// The newest complete extraction of a meeting that read a transcript equal to the one of
    /// its current input revision, on any input revision. `None` when the current revision has
    /// no transcript yet. A run recorded before runs kept their transcript's hash never matches.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn current_transcript_complete_extraction(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT extractions.id, extractions.meeting_id, extractions.input_revision,
                    extractions.prompt_version, extractions.runner, extractions.model,
                    extractions.repair_turns, extractions.status, extractions.extraction,
                    extractions.failure_code, extractions.recorded_at
             FROM meetings
             JOIN meeting_transcripts AS current
               ON current.meeting_id = meetings.id
              AND current.input_revision = meetings.input_revision
             JOIN extractions
               ON extractions.meeting_id = meetings.id
              AND extractions.transcript_sha256 = current.transcript_sha256
             WHERE meetings.id = $1 AND extractions.status = 'complete'
             ORDER BY extractions.id DESC LIMIT 1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }

    /// The newest extraction run of any status that read a transcript equal to the one of the
    /// meeting's current input revision. `None` when no run read it.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn current_transcript_latest_extraction(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT extractions.id, extractions.meeting_id, extractions.input_revision,
                    extractions.prompt_version, extractions.runner, extractions.model,
                    extractions.repair_turns, extractions.status, extractions.extraction,
                    extractions.failure_code, extractions.recorded_at
             FROM meetings
             JOIN meeting_transcripts AS current
               ON current.meeting_id = meetings.id
              AND current.input_revision = meetings.input_revision
             JOIN extractions
               ON extractions.meeting_id = meetings.id
              AND extractions.transcript_sha256 = current.transcript_sha256
             WHERE meetings.id = $1
             ORDER BY extractions.id DESC LIMIT 1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }

    /// The newest complete extraction of a meeting, whatever transcript it read.
    ///
    /// # Errors
    /// Returns [`Error::Corrupt`] for a row that breaks the table's checks, and
    /// [`Error::Database`] when the read fails.
    pub async fn newest_complete_extraction(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ExtractionRecord>> {
        let row = sqlx::query_as!(
            ExtractionRow,
            "SELECT id, meeting_id, input_revision, prompt_version, runner, model, repair_turns,
                    status, extraction, failure_code, recorded_at
             FROM extractions WHERE meeting_id = $1 AND status = 'complete'
             ORDER BY id DESC LIMIT 1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(ExtractionRow::into_record).transpose()
    }
}

struct ExtractionRow {
    id: i64,
    meeting_id: uuid::Uuid,
    input_revision: i64,
    prompt_version: String,
    runner: String,
    model: String,
    repair_turns: i16,
    status: String,
    extraction: Option<serde_json::Value>,
    failure_code: Option<String>,
    recorded_at: time::OffsetDateTime,
}

impl ExtractionRow {
    fn into_record(self) -> Result<ExtractionRecord> {
        let body = match (self.status.as_str(), self.extraction, self.failure_code) {
            ("complete", Some(extraction), None) => ExtractionBody::Complete(extraction),
            ("partial", None, Some(failure_code)) => ExtractionBody::Partial { failure_code },
            ("empty", None, None) => ExtractionBody::Empty,
            _ => {
                return Err(Error::Corrupt {
                    field: "extractions.status",
                });
            }
        };
        Ok(ExtractionRecord {
            id: self.id,
            meeting_id: MeetingId::from_uuid(self.meeting_id),
            input_revision: InputRevision::from_i64(self.input_revision),
            prompt_version: self.prompt_version,
            runner: self.runner,
            model: self.model,
            repair_turns: u8::try_from(self.repair_turns).map_err(|_| Error::Corrupt {
                field: "extractions.repair_turns",
            })?,
            recorded_at: clock::from_db(self.recorded_at, "recorded_at")?,
            body,
        })
    }
}
