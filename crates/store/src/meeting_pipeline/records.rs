//! Layer 2 records the meeting pipeline derives per input revision: the parsed transcript and
//! the calendar match. Each is rebuilt from observations by running its step again, except a
//! transcript `lifefs import mc` read from an mc note (decision 99).

use lifefs_core::{InputRevision, MeetingId, ObservationId, PipelineVersion, TranscriptSha256};

use super::InputObservation;
use crate::{Error, Result, Store};

/// Whether a transcript is long enough for a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptVerdict {
    Kept,
    /// Under 3 segments, or a huddle under 120 s. The call ends with no note.
    TooShort,
}

impl TranscriptVerdict {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::TooShort => "too_short",
        }
    }

    fn parse(stored: &str) -> Result<Self> {
        match stored {
            "kept" => Ok(Self::Kept),
            "too_short" => Ok(Self::TooShort),
            _ => Err(Error::Corrupt { field: "verdict" }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewTranscript {
    pub meeting: MeetingId,
    pub input_revision: InputRevision,
    pub pipeline_version: PipelineVersion,
    pub verdict: TranscriptVerdict,
    pub segment_count: u32,
    /// Bodies the parser skipped. A deploy of a newer pipeline version runs the step again when
    /// this is above 0.
    pub unreadable_bodies: u32,
    pub duration_ms: i64,
    pub transcript_sha256: TranscriptSha256,
    /// A `lifefs_core::Transcript` as JSON.
    pub transcript: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct StoredTranscript {
    pub verdict: TranscriptVerdict,
    pub transcript_sha256: TranscriptSha256,
    pub transcript: serde_json::Value,
}

/// Why no calendar event matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMatchReason {
    Huddle,
    NoAccount,
    NoOverlappingEvent,
}

impl NoMatchReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Huddle => "huddle",
            Self::NoAccount => "no_account",
            Self::NoOverlappingEvent => "no_overlapping_event",
        }
    }
}

/// The stored outcome of a calendar match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarMatchRecord {
    Matched {
        event_observation: ObservationId,
        title: Option<String>,
        invited_names: Vec<String>,
    },
    Unmatched(NoMatchReason),
}

/// Counts the bodies the deployed parser cannot read in one input revision's observations, in
/// parser order. The caller passes it because the store never links a source crate.
pub type UnreadableProbe = dyn Fn(&[InputObservation]) -> u32 + Send + Sync;

impl Store {
    /// Runs the transcribe step again on every meeting whose current transcript skipped
    /// unreadable bodies under a pipeline version other than `version`, when the deployed parser
    /// reads at least one of them (decision 18). A body no parser reads would otherwise add a
    /// revision and a chain rerun at every deploy and rollback. A cancelled meeting stays held.
    /// Returns how many meetings got a new revision.
    ///
    /// The probe parses outside any transaction, so a slow parse holds no lock. A probe that
    /// panics skips that meeting, and the deploy goes on.
    /// Each meeting's write runs in its own transaction and is skipped when the transcript
    /// changed while the probe ran.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub(crate) async fn resubmit_unreadable(
        &self,
        version: &PipelineVersion,
        unreadable_now: &UnreadableProbe,
    ) -> Result<u64> {
        let transcripts = sqlx::query!(
            "SELECT transcript.meeting_id, transcript.input_revision, transcript.unreadable_bodies
             FROM meeting_transcripts AS transcript
             JOIN meetings ON meetings.id = transcript.meeting_id
              AND meetings.input_revision = transcript.input_revision
             WHERE transcript.unreadable_bodies > 0 AND transcript.pipeline_version <> $1
               AND transcript.probed_pipeline_version IS DISTINCT FROM $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions AS gone
                               WHERE gone.meeting_id = transcript.meeting_id)
             ORDER BY transcript.meeting_id",
            version.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        let mut resubmitted = 0;
        for transcript in transcripts {
            let meeting = MeetingId::from_uuid(transcript.meeting_id);
            let revision = InputRevision::from_i64(transcript.input_revision);
            let mut connection = self.pool.acquire().await?;
            let observations =
                super::input_observations_in(&mut connection, meeting, revision).await?;
            drop(connection);
            // A panic leaves the meeting unprobed, so the next deploy asks again. The panic
            // hook has logged it.
            let Ok(unreadable) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                unreadable_now(&observations)
            })) else {
                continue;
            };
            let stored_unreadable = u32::try_from(transcript.unreadable_bodies).unwrap_or(0);
            let reads_more = unreadable < stored_unreadable;
            if apply_probe(&self.pool, meeting, revision, version, reads_more).await? {
                resubmitted += 1;
            }
        }
        Ok(resubmitted)
    }

    /// Records the transcript the transcribe step parsed from one input revision. A rerun on the
    /// same revision replaces it, an imported one included (decision 99).
    ///
    /// # Errors
    /// [`Error::Database`], for one when the revision has no input.
    pub async fn put_transcript(&self, new: &NewTranscript) -> Result<()> {
        sqlx::query!(
            "INSERT INTO meeting_transcripts (meeting_id, input_revision, pipeline_version,
                                              verdict, segment_count, unreadable_bodies,
                                              duration_ms, transcript_sha256, transcript, provenance)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'transcribe_step')
             ON CONFLICT (meeting_id, input_revision) DO UPDATE SET
               provenance = EXCLUDED.provenance,
               pipeline_version = EXCLUDED.pipeline_version, probed_pipeline_version = NULL,
               verdict = EXCLUDED.verdict,
               segment_count = EXCLUDED.segment_count,
               unreadable_bodies = EXCLUDED.unreadable_bodies,
               duration_ms = EXCLUDED.duration_ms,
               transcript_sha256 = EXCLUDED.transcript_sha256,
               transcript = EXCLUDED.transcript, made_at = now()",
            new.meeting.as_uuid(),
            new.input_revision.as_i64(),
            new.pipeline_version.as_str(),
            new.verdict.as_str(),
            i32::try_from(new.segment_count).unwrap_or(i32::MAX),
            i32::try_from(new.unreadable_bodies).unwrap_or(i32::MAX),
            new.duration_ms,
            new.transcript_sha256.as_bytes().as_slice(),
            new.transcript,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The transcript of one input revision, if its step ran.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Corrupt`].
    pub async fn transcript(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
    ) -> Result<Option<StoredTranscript>> {
        let row = sqlx::query!(
            "SELECT verdict, transcript_sha256, transcript FROM meeting_transcripts
             WHERE meeting_id = $1 AND input_revision = $2",
            meeting.as_uuid(),
            revision.as_i64(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(StoredTranscript {
                verdict: TranscriptVerdict::parse(&row.verdict)?,
                transcript_sha256: stored_sha256(&row.transcript_sha256)?,
                transcript: row.transcript,
            })
        })
        .transpose()
    }

    /// The transcript hash of one input revision, if its step ran.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn transcript_sha256(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
    ) -> Result<Option<TranscriptSha256>> {
        sqlx::query_scalar!(
            "SELECT transcript_sha256 FROM meeting_transcripts
             WHERE meeting_id = $1 AND input_revision = $2",
            meeting.as_uuid(),
            revision.as_i64(),
        )
        .fetch_optional(&self.pool)
        .await?
        .map(|stored| stored_sha256(&stored))
        .transpose()
    }

    /// The verdict on the transcript of the meeting's current input revision, if its step ran.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Corrupt`].
    pub async fn current_transcript_verdict(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<TranscriptVerdict>> {
        sqlx::query_scalar!(
            "SELECT transcript.verdict FROM meetings
             JOIN meeting_transcripts AS transcript
               ON transcript.meeting_id = meetings.id
              AND transcript.input_revision = meetings.input_revision
             WHERE meetings.id = $1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?
        .map(|verdict| TranscriptVerdict::parse(&verdict))
        .transpose()
    }

    /// Records the calendar match of one input revision. A rerun replaces it.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn put_calendar_match(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        record: &CalendarMatchRecord,
    ) -> Result<()> {
        let (verdict, reason, event, title, invited) = match record {
            CalendarMatchRecord::Matched {
                event_observation,
                title,
                invited_names,
            } => (
                "matched",
                None,
                Some(event_observation.as_uuid()),
                title.as_deref(),
                serde_json::to_value(invited_names)?,
            ),
            CalendarMatchRecord::Unmatched(reason) => (
                "unmatched",
                Some(reason.as_str()),
                None,
                None,
                serde_json::Value::Array(Vec::new()),
            ),
        };
        sqlx::query!(
            "INSERT INTO meeting_calendar_matches (meeting_id, input_revision, verdict, no_match_reason,
                                           event_observation_id, event_title, invited_names)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (meeting_id, input_revision) DO UPDATE SET
               verdict = EXCLUDED.verdict, no_match_reason = EXCLUDED.no_match_reason,
               event_observation_id = EXCLUDED.event_observation_id,
               event_title = EXCLUDED.event_title, invited_names = EXCLUDED.invited_names,
               made_at = now()",
            meeting.as_uuid(),
            revision.as_i64(),
            verdict,
            reason,
            event,
            title,
            invited,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The calendar match of one input revision, if its step ran. A meeting `lifefs import mc`
    /// brought in has mc's frozen match until its own step runs.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Corrupt`].
    pub async fn calendar_match(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
    ) -> Result<Option<CalendarMatchRecord>> {
        let row = sqlx::query!(
            "SELECT verdict, no_match_reason, event_observation_id, event_title, invited_names
             FROM meeting_calendar_matches WHERE meeting_id = $1 AND input_revision = $2",
            meeting.as_uuid(),
            revision.as_i64(),
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return super::mc_imported::frozen_calendar_match(&self.pool, meeting).await;
        };
        let record = match (row.verdict.as_str(), row.event_observation_id) {
            ("matched", Some(event)) => CalendarMatchRecord::Matched {
                event_observation: ObservationId::from_uuid(event),
                title: row.event_title,
                invited_names: serde_json::from_value(row.invited_names)?,
            },
            ("unmatched", None) => {
                CalendarMatchRecord::Unmatched(match row.no_match_reason.as_deref() {
                    Some("huddle") => NoMatchReason::Huddle,
                    Some("no_account") => NoMatchReason::NoAccount,
                    Some("no_overlapping_event") => NoMatchReason::NoOverlappingEvent,
                    _ => {
                        return Err(Error::Corrupt {
                            field: "no_match_reason",
                        });
                    }
                })
            }
            _ => return Err(Error::Corrupt { field: "verdict" }),
        };
        Ok(Some(record))
    }
}

/// Records one probe's answer under the meeting lock, when the meeting is still on `revision`:
/// a resubmit when the parser reads more bodies, otherwise the probed version, so the next
/// deploy of this version skips the reparse. Returns whether the meeting got a new revision.
async fn apply_probe(
    pool: &sqlx::PgPool,
    meeting: MeetingId,
    revision: InputRevision,
    version: &PipelineVersion,
    reads_more: bool,
) -> Result<bool> {
    let mut transaction = pool.begin().await?;
    if super::chain::lock_meeting(&mut transaction, meeting).await? != revision {
        return Ok(false);
    }
    let is_revised = if reads_more {
        let submission =
            super::submit(&mut transaction, meeting, None, super::Resubmit::Always).await?;
        matches!(submission, super::Submission::Revised(_))
    } else {
        sqlx::query!(
            "UPDATE meeting_transcripts SET probed_pipeline_version = $3
             WHERE meeting_id = $1 AND input_revision = $2",
            meeting.as_uuid(),
            revision.as_i64(),
            version.as_str(),
        )
        .execute(&mut *transaction)
        .await?;
        false
    };
    transaction.commit().await?;
    Ok(is_revised)
}

/// A transcript hash as the store keeps it. The column's CHECK holds it to 32 bytes.
pub(crate) fn stored_sha256(stored: &[u8]) -> Result<TranscriptSha256> {
    TranscriptSha256::from_stored(stored).map_err(|_| Error::Corrupt {
        field: "transcript_sha256",
    })
}
