//! Queuing a call's transcribe step again when a stored line changes what it would merge: a
//! new `transcripts_complete` line, a capture whose second edge moves lines between calls, or
//! changed speaker rows.

use jiff::Timestamp;
use lifefs_core::{CallId, CallKey, MeetingId};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use super::lines::{LineKind, lines_of_call};
use super::{key_book, owning_call_in};
use crate::meeting_pipeline::{Resubmit, Submission, submit_input_in};
use crate::{Error, Result, Store, calls};

/// What storing a line did to its call's transcript step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptRerun {
    /// The line asks for none: it is not a new `transcripts_complete`, `diarization` or capture
    /// edge line, or the capture it closed moved no merged line.
    NotDue,
    /// No call of the key owns the capture yet. The lines join when the call opens.
    NoCall,
    /// The call has not ended, so it has no meeting. Its first transcribe job reads the lines.
    CallOpen,
    /// `transcribe` is queued on a new revision of the meeting's input.
    Queued,
    /// A person cancelled the meeting's chain. The revision is stored; their retry runs it.
    Held,
}

impl TranscriptRerun {
    /// The one of two outcomes that says more, for a write that asked several calls.
    fn or(self, other: Self) -> Self {
        let rank = |rerun: Self| match rerun {
            Self::NotDue => 0,
            Self::NoCall => 1,
            Self::CallOpen => 2,
            Self::Held => 3,
            Self::Queued => 4,
        };
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// Queues `transcribe` again for the meetings of the calls a new capture edge said at `at` can
/// move lines between. The edge closes a capture when the other edge is stored already; the
/// ownership rule then reads the capture, so a line near a call's edge can change call. Only a
/// call that owns a `transcripts_complete` or `diarization` line reruns: the windows count only
/// after the first, and the speaker names come from the second. A call that gets neither later
/// queues its own rerun when it does.
pub(super) async fn rerun_near_capture(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
) -> Result<TranscriptRerun> {
    let near = key_book(connection, key.as_str())
        .await?
        .calls_near_capture_edge(at);
    let mut rerun = TranscriptRerun::NotDue;
    for call in near {
        let merged_lines = lines_of_call(
            connection,
            call,
            &[LineKind::TranscriptsComplete, LineKind::Diarization],
        )
        .await?;
        if !merged_lines.is_empty() {
            rerun = rerun.or(rerun_transcript_in(connection, call).await?);
        }
    }
    Ok(rerun)
}

/// Queues `transcribe` again for the meeting of the call that owns a new `transcripts_complete`
/// line said at `capture_ended_at`.
pub(super) async fn rerun_transcript(
    connection: &mut PgConnection,
    key: &CallKey,
    capture_ended_at: Timestamp,
) -> Result<TranscriptRerun> {
    let Some(call) = owning_call_in(connection, key, capture_ended_at).await? else {
        return Ok(TranscriptRerun::NoCall);
    };
    rerun_transcript_in(connection, call).await
}

/// Queues `transcribe` again for the meeting of `call`, after its speaker rows changed: a
/// diarization line was matched, or the owner assigned or merged a speaker. The merged
/// transcript prints speaker names, so it must be merged again to carry the change.
///
/// # Errors
/// [`Error::Corrupt`] when the new revision queued no job, or [`Error::Database`].
pub async fn rerun_transcript_of_call(store: &Store, call: CallId) -> Result<TranscriptRerun> {
    let mut transaction = store.pool.begin().await?;
    calls::lock(&mut transaction).await?;
    let rerun = rerun_transcript_in(&mut transaction, call).await?;
    transaction.commit().await?;
    Ok(rerun)
}

async fn rerun_transcript_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<TranscriptRerun> {
    let input = sqlx::query(
        "SELECT m.id, i.observation_ids FROM calls c
         JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
         JOIN meeting_inputs i ON i.meeting_id = m.id
         WHERE c.id = $1 ORDER BY i.input_revision DESC LIMIT 1",
    )
    .bind(call.as_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    let Some(input) = input else {
        return Ok(TranscriptRerun::CallOpen);
    };
    let meeting = MeetingId::from_uuid(input.try_get("id")?);
    let observations: Vec<Uuid> = input.try_get("observation_ids")?;
    // The same set on a new revision: the audio lines are not in the set, so only `Always`
    // runs the step again.
    let submission = submit_input_in(connection, meeting, observations, Resubmit::Always).await?;
    match submission {
        Submission::Revised(_) => Ok(TranscriptRerun::Queued),
        Submission::Held(_) => Ok(TranscriptRerun::Held),
        // `Resubmit::Always` opens a revision every time, so no job was queued and the rerun
        // is lost if this arm is reached.
        Submission::Unchanged(_) => Err(Error::Corrupt {
            field: "meeting input revision for a transcript rerun",
        }),
    }
}
