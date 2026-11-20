//! Queuing a call's transcribe step again when a stored line changes what it would merge: a
//! new `transcripts_complete` line, a capture whose second edge moves lines between calls, or
//! changed speaker rows.

use std::collections::BTreeSet;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, CallKey, MeetingId};
use sqlx::PgConnection;
use uuid::Uuid;

use super::lines::{LineKind, line_times_of_key};
use super::ownership::KeyBook;
use super::{key_book, owning_call_in, said_at};
use crate::meeting_pipeline::{Resubmit, Submission, submit_input_in};
use crate::{Error, ObservationWrite, Result, Store, calls};

/// What storing a line did to its call's transcript step. The order ranks how much an outcome
/// says, so a write that asked several calls reports the greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TranscriptRerun {
    /// The line asks for none: it is not a new `transcripts_complete`, `diarization` or capture
    /// edge line, or the capture edge moved no merged line.
    NotDue,
    /// No call of the key owns the capture yet. The lines join when the call opens.
    NoCall,
    /// The call has not ended, so it has no meeting. Its first transcribe job reads the lines.
    CallOpen,
    /// A person cancelled the meeting's chain. The revision is stored; their retry runs it.
    Held,
    /// `transcribe` is queued on a new revision of the meeting's input.
    Queued,
}

/// The lines a transcript merges or reads to place the windows, and so the lines whose move
/// between calls, or between captures, reruns the calls.
const MERGED_KINDS: [LineKind; 4] = [
    LineKind::CaptureStarted,
    LineKind::TranscriptWindow,
    LineKind::TranscriptsComplete,
    LineKind::Diarization,
];

/// The key's book before a capture edge is stored, to find the lines the edge moves. `None`
/// for every other line.
pub(super) async fn book_before_edge(
    connection: &mut PgConnection,
    line: &CallAudioLine,
) -> Result<Option<KeyBook>> {
    match line {
        CallAudioLine::CaptureStarted { call_key, .. }
        | CallAudioLine::CaptureEnded { call_key, .. } => {
            Ok(Some(key_book(connection, call_key.as_str()).await?))
        }
        CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. } => Ok(None),
    }
}

/// What a stored line asks of its calls' transcribe steps, queued in the line's transaction so
/// a retry of the same bytes, which asks nothing, loses no rerun. `book_before` is
/// [`book_before_edge`] of the line.
pub(super) async fn rerun_after_put(
    transaction: &mut PgConnection,
    observation: ObservationWrite,
    line: &CallAudioLine,
    book_before: Option<KeyBook>,
) -> Result<TranscriptRerun> {
    match (observation, line, &book_before) {
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::CaptureStarted { call_key, .. }
            | CallAudioLine::CaptureEnded { call_key, .. },
            Some(before),
        ) => rerun_moved_lines(transaction, call_key, before).await,
        (ObservationWrite::Inserted(_), CallAudioLine::TranscriptsComplete { call_key, .. }, _) => {
            rerun_transcript(transaction, call_key, said_at(line)).await
        }
        // A diarization line queues nothing here: the rerun must read the speaker rows, which
        // the intake writes after this commit. The intake then calls
        // [`rerun_transcript_of_call`].
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. },
            _,
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _, _) => {
            Ok(TranscriptRerun::NotDue)
        }
    }
}

/// Queues `transcribe` again for the meetings of the calls a new capture edge moved a merged
/// line between, or whose lines it moved to another capture. `before` is the key's book read
/// before the edge was stored. Each stored line's owner and capture are asked of both books, so
/// a call that gained a line and one that lost its last line both rerun, however far the rule
/// reached. A call whose diarization moved writes its speaker rows again in its transcribe step.
pub(super) async fn rerun_moved_lines(
    connection: &mut PgConnection,
    key: &CallKey,
    before: &KeyBook,
) -> Result<TranscriptRerun> {
    let after = key_book(connection, key.as_str()).await?;
    let times = line_times_of_key(connection, key.as_str(), &MERGED_KINDS).await?;
    let mut moved: BTreeSet<CallId> = BTreeSet::new();
    for said_at in times {
        let place = |book: &KeyBook| {
            (
                book.owning_call(said_at),
                book.capture_started_near(said_at),
            )
        };
        let (owner_before, capture_before) = place(before);
        let (owner_after, capture_after) = place(&after);
        if (owner_before, capture_before) != (owner_after, capture_after) {
            moved.extend(owner_before.into_iter().chain(owner_after));
        }
    }
    let mut rerun = TranscriptRerun::NotDue;
    for call in moved {
        rerun = rerun.max(rerun_transcript_in(connection, call).await?);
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
    let meeting: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM calls c
         JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
         WHERE c.id = $1",
    )
    .bind(call.as_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    match meeting {
        Some(meeting) => resubmit_latest(connection, MeetingId::from_uuid(meeting)).await,
        None => Ok(TranscriptRerun::CallOpen),
    }
}

/// Queues `transcribe` again for `meeting`, after the echo pass stored a judgement that mutes
/// lines: the new revision's transcribe step applies it.
///
/// # Errors
/// [`Error::Corrupt`] when the new revision queued no job, or [`Error::Database`].
pub async fn rerun_transcript_of_meeting(
    store: &Store,
    meeting: MeetingId,
) -> Result<TranscriptRerun> {
    let mut transaction = store.pool.begin().await?;
    let rerun = resubmit_latest(&mut transaction, meeting).await?;
    transaction.commit().await?;
    Ok(rerun)
}

/// Submits the meeting's latest input again as a new revision. `CallOpen` when the meeting has
/// no input yet.
async fn resubmit_latest(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<TranscriptRerun> {
    let observations: Option<Vec<Uuid>> = sqlx::query_scalar(
        "SELECT observation_ids FROM meeting_inputs WHERE meeting_id = $1
         ORDER BY input_revision DESC LIMIT 1",
    )
    .bind(meeting.as_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    let Some(observations) = observations else {
        return Ok(TranscriptRerun::CallOpen);
    };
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
