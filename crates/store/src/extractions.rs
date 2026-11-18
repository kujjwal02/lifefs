//! Layer 2 extractions: the notes `lifefs-extraction` derived from a meeting's transcript.
//! Append-only. The notes stay a JSON document here; `lifefs-extraction` owns their shape.

use jiff::Timestamp;
use lifefs_core::{InputRevision, MeetingId};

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
            "INSERT INTO extractions (meeting_id, input_revision, prompt_version, runner, model,
                                      repair_turns, status, extraction, failure_code)
             SELECT id, $2, $3, $4, $5, $6, $7, $8, $9 FROM meetings WHERE id = $1
             RETURNING id",
            new.meeting_id.as_uuid(),
            new.input_revision.as_i64(),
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
        let row = sqlx::query!(
            "SELECT id, meeting_id, input_revision, prompt_version, runner, model, repair_turns,
                    status, extraction, failure_code, recorded_at
             FROM extractions WHERE meeting_id = $1 ORDER BY id DESC LIMIT 1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let body = match (row.status.as_str(), row.extraction, row.failure_code) {
            ("complete", Some(extraction), None) => ExtractionBody::Complete(extraction),
            ("partial", None, Some(failure_code)) => ExtractionBody::Partial { failure_code },
            ("empty", None, None) => ExtractionBody::Empty,
            _ => {
                return Err(Error::Corrupt {
                    field: "extractions.status",
                });
            }
        };
        Ok(Some(ExtractionRecord {
            id: row.id,
            meeting_id: MeetingId::from_uuid(row.meeting_id),
            input_revision: InputRevision::from_i64(row.input_revision),
            prompt_version: row.prompt_version,
            runner: row.runner,
            model: row.model,
            repair_turns: u8::try_from(row.repair_turns).map_err(|_| Error::Corrupt {
                field: "extractions.repair_turns",
            })?,
            recorded_at: clock::from_db(row.recorded_at, "recorded_at")?,
            body,
        }))
    }
}
