//! Lines that change call or capture when a key's book changes, and what the move asks of the
//! calls on both sides. The book changes when a capture edge closes a capture, and when the call
//! book opens, ends, reopens or settles a call of the key. The rule is asked of the book before
//! and after the change, for every stored line a transcript merges; a line whose call or
//! capture differs has moved.
//!
//! - Each call that gained a diarization line strips its diarization lines again (decision 89):
//!   the line may bring vectors into a call that holds a forget, or bring a forget into a call
//!   whose other captures hold vectors.
//! - Each call that gained a line and whose meeting is deleted hides or erases its call audio
//!   again (decision 65): the late sweep reads only lines received after its last check.
//! - Each call on either side queues its transcribe step again, except the call whose own write
//!   queues its first job or reopens it. A call whose diarization moved writes its speaker rows
//!   again in that step.

use std::collections::BTreeSet;

use lifefs_core::{CallId, CallKey, ClosedSet as _, JobKind, JobState};
use sqlx::PgConnection;

use super::key_book;
use super::lines::{LineKind, line_times_of_key};
use super::ownership::{KeyBook, Span};
use super::rerun::{TranscriptRerun, rerun_transcript_in};
use crate::Result;
use crate::library::cover_moved_call_audio;
use crate::voice_redaction::strip_call_in;

/// The lines a transcript merges or reads to place the windows, and so the lines whose move
/// between calls, or between captures, reruns the calls.
const MERGED_KINDS: [LineKind; 4] = [
    LineKind::CaptureStarted,
    LineKind::TranscriptWindow,
    LineKind::TranscriptsComplete,
    LineKind::Diarization,
];

/// What the call book's write did to one call of a key.
pub(crate) struct CallSpanChange {
    pub(crate) call: CallId,
    pub(crate) before: SpanBefore,
    /// Whether the write itself starts the call's next transcript: an end queues its first job,
    /// and a reopened call queues one when it ends again.
    pub(crate) own_job: OwnJob,
}

/// The call's span before the write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpanBefore {
    /// The write opened the call.
    Opened,
    Was(Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnJob {
    /// The write queues the call's job, or the call's next end will.
    Queued,
    /// The call's span moved with no job of its own, such as a settled end.
    NotQueued,
}

/// Moves the lines a call book write moved: `change` names the one call whose span changed,
/// in the caller's transaction under the call book lock.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored line that does not parse, or
/// [`crate::Error::Database`].
pub(crate) async fn after_call_span_change(
    connection: &mut PgConnection,
    key: &str,
    change: &CallSpanChange,
) -> Result<()> {
    let after = key_book(connection, key).await?;
    let before = after.with_call_span(
        change.call,
        match change.before {
            SpanBefore::Opened => None,
            SpanBefore::Was(span) => Some(span),
        },
    );
    let own_job = match change.own_job {
        OwnJob::Queued => Some(change.call),
        OwnJob::NotQueued => None,
    };
    settle_moves(connection, key, &before, &after, own_job).await?;
    Ok(())
}

/// Moves the lines a new capture edge moved. `before` is the key's book read before the edge was
/// stored.
pub(super) async fn after_capture_edge(
    connection: &mut PgConnection,
    key: &CallKey,
    before: &KeyBook,
) -> Result<TranscriptRerun> {
    let after = key_book(connection, key.as_str()).await?;
    settle_moves(connection, key.as_str(), before, &after, None).await
}

/// Each stored line's owner and capture are asked of both books, so a call that gained a line
/// and one that lost its last line both act, however far the rule reached.
async fn settle_moves(
    connection: &mut PgConnection,
    key: &str,
    before: &KeyBook,
    after: &KeyBook,
    own_job: Option<CallId>,
) -> Result<TranscriptRerun> {
    let mut moved: BTreeSet<CallId> = BTreeSet::new();
    let mut gained_line: BTreeSet<CallId> = BTreeSet::new();
    let mut gained_diarization: BTreeSet<CallId> = BTreeSet::new();
    for line in line_times_of_key(connection, key, &MERGED_KINDS).await? {
        let place = |book: &KeyBook| {
            (
                book.owning_call(line.said_at),
                book.capture_started_near(line.said_at, line.kind.moment()),
            )
        };
        let (owner_before, capture_before) = place(before);
        let (owner_after, capture_after) = place(after);
        if (owner_before, capture_before) == (owner_after, capture_after) {
            continue;
        }
        moved.extend(owner_before.into_iter().chain(owner_after));
        if owner_before != owner_after {
            gained_line.extend(owner_after);
            if line.kind == LineKind::Diarization {
                gained_diarization.extend(owner_after);
            }
        }
    }
    for call in gained_diarization {
        strip_call_in(connection, call).await?;
    }
    for call in gained_line {
        cover_moved_call_audio(connection, call).await?;
    }
    let mut rerun = TranscriptRerun::NotDue;
    for call in moved.into_iter().filter(|call| Some(*call) != own_job) {
        let call_rerun = if has_transcribe_due(connection, call).await? {
            TranscriptRerun::Queued
        } else {
            rerun_transcript_in(connection, call).await?
        };
        rerun = rerun.max(call_rerun);
    }
    Ok(rerun)
}

/// Whether the latest revision of the call's meeting has a transcribe job that has not run yet.
/// That job reads the lines where they are when it runs, so a move needs no new revision: an
/// end that queued the first job and then settled its time in the same write stays one revision.
///
/// The job row stays locked to the end of the move's transaction. A lease in flight makes this
/// read wait and then see the job leased, so the move queues a new revision. A lease that comes
/// later skips the locked row until the move commits, and then reads the moved lines.
async fn has_transcribe_due(connection: &mut PgConnection, call: CallId) -> Result<bool> {
    let due_states = [JobState::Queued.as_str(), JobState::WaitingRetry.as_str()];
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    let due_jobs = sqlx::query_scalar!(
        "SELECT j.id FROM calls c
         JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
         JOIN jobs j ON j.meeting_id = m.id AND j.kind = $2
          AND j.input_revision = m.input_revision AND j.state = ANY($3)
         WHERE c.id = $1
         FOR UPDATE OF j",
        call.as_uuid(),
        JobKind::Transcribe.as_str(),
        &due_states[..] as &[&str],
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(!due_jobs.is_empty())
}
