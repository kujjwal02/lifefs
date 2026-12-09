//! Queuing a call's transcribe step again when a stored line changes what it would merge: a
//! new `transcripts_complete` line, a new `language_check_complete` line after window lines heard
//! as not English (decision 120), a capture whose second edge moves lines between calls
//! (`moves`), or changed speaker rows.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, CallKey, HeardAs, MeetingId};
use sqlx::PgConnection;

use super::lines::{CaptureMoment, LineKind, lines_of_call, not_english_window_starts};
use super::moves::after_capture_edge;
use super::ownership::KeyBook;
use super::{key_book, owning_call_in, said_at};
use crate::meeting_pipeline::{Resubmit, Submission, submit_input_in};
use crate::{Error, ObservationWrite, Result, Store, calls};

/// What storing a line did to its call's transcript step. The order ranks how much an outcome
/// says, so a write that asked several calls reports the greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TranscriptRerun {
    /// The line asks for none: it is not a new `transcripts_complete`,
    /// `language_check_complete`, late `not_english` window, `diarization` or capture edge line,
    /// or the capture edge moved no merged line.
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
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => Ok(None),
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
        ) => after_capture_edge(transaction, call_key, before).await,
        (ObservationWrite::Inserted(_), CallAudioLine::TranscriptsComplete { call_key, .. }, _) => {
            rerun_transcript(transaction, call_key, said_at(line)).await
        }
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::TranscriptWindow {
                call_key,
                heard_as: HeardAs::NotEnglish,
                window_started_at,
                ..
            },
            _,
        ) => rerun_after_late_not_english(transaction, call_key, *window_started_at).await,
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::LanguageCheckComplete { call_key, at },
            _,
        ) => rerun_after_language_check(transaction, call_key, *at).await,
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
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. },
            _,
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _, _) => {
            Ok(TranscriptRerun::NotDue)
        }
    }
}

/// Queues `transcribe` again once for a new `language_check_complete` line, said at its
/// capture's end, when the capture holds its `transcripts_complete` line and a `not_english`
/// window line. The Mac's spoken-language step sends this line after its window lines, so the
/// whole step costs one revision. A check that heard every window in English, or settled English
/// once the job's runs were spent (decision 125), queues nothing. A line that reaches the server
/// ahead of its `transcripts_complete` line queues nothing either: that line's rerun reads every
/// window.
async fn rerun_after_language_check(
    connection: &mut PgConnection,
    key: &CallKey,
    capture_ended_at: Timestamp,
) -> Result<TranscriptRerun> {
    let book = key_book(connection, key.as_str()).await?;
    let Some(call) = book.owning_call(capture_ended_at) else {
        return Ok(TranscriptRerun::NoCall);
    };
    let Some(capture) = book.capture_started_near(capture_ended_at, CaptureMoment::End) else {
        return Ok(TranscriptRerun::NotDue);
    };
    let has_not_english = not_english_window_starts(connection, key.as_str())
        .await?
        .into_iter()
        .any(|started_at| {
            book.owning_call(started_at) == Some(call)
                && book.capture_started_near(started_at, CaptureMoment::Inside) == Some(capture)
        });
    if !has_not_english {
        return Ok(TranscriptRerun::NotDue);
    }
    let kinds = [LineKind::TranscriptsComplete];
    let is_closed = !lines_of_capture(connection, call, capture, &kinds)
        .await?
        .is_empty();
    if is_closed {
        rerun_transcript_in(connection, call).await
    } else {
        Ok(TranscriptRerun::NotDue)
    }
}

/// Queues `transcribe` again for a new `not_english` window line only when it reaches the server
/// after both its capture's `transcripts_complete` and `language_check_complete` lines. The
/// outbox keeps a session's rows in order through its retries, so that happens only when the
/// server refused the line and the owner sends refused rows again (`requeue_rejected`); each such
/// line then opens its own revision. In the order the Mac sends them, the later of the closing
/// lines reruns the step and reads the window, so the window line queues nothing. The merge
/// prefers these lines over the window's local words.
async fn rerun_after_late_not_english(
    connection: &mut PgConnection,
    key: &CallKey,
    window_started_at: Timestamp,
) -> Result<TranscriptRerun> {
    let book = key_book(connection, key.as_str()).await?;
    // The closing line reports a call that is missing; each window line would repeat it.
    let (Some(call), Some(capture)) = (
        book.owning_call(window_started_at),
        book.capture_started_near(window_started_at, CaptureMoment::Inside),
    ) else {
        return Ok(TranscriptRerun::NotDue);
    };
    let kinds = [
        LineKind::TranscriptsComplete,
        LineKind::LanguageCheckComplete,
    ];
    let lines = lines_of_capture(connection, call, capture, &kinds).await?;
    let is_closed = lines
        .iter()
        .any(|line| matches!(line, CallAudioLine::TranscriptsComplete { .. }));
    let is_checked = lines
        .iter()
        .any(|line| matches!(line, CallAudioLine::LanguageCheckComplete { .. }));
    if is_closed && is_checked {
        rerun_transcript_in(connection, call).await
    } else {
        Ok(TranscriptRerun::NotDue)
    }
}

/// The lines of `kinds` that `call` owns in the closed capture that started at `capture`.
async fn lines_of_capture(
    connection: &mut PgConnection,
    call: CallId,
    capture: Timestamp,
    kinds: &[LineKind],
) -> Result<Vec<CallAudioLine>> {
    Ok(lines_of_call(connection, call, kinds)
        .await?
        .into_iter()
        .filter(|owned| owned.capture_started_at == Some(capture))
        .map(|owned| owned.line)
        .collect())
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

pub(super) async fn rerun_transcript_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<TranscriptRerun> {
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    let meeting = sqlx::query_scalar!(
        "SELECT m.id FROM calls c
         JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
         WHERE c.id = $1",
        call.as_uuid(),
    )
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
/// no input yet; a meeting with input gets `Queued` or `Held`.
pub(crate) async fn resubmit_latest(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<TranscriptRerun> {
    let observations = sqlx::query_scalar!(
        "SELECT observation_ids FROM meeting_inputs WHERE meeting_id = $1
         ORDER BY input_revision DESC LIMIT 1",
        meeting.as_uuid(),
    )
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
