//! A render that runs again on its revision when a fact it reads beside its input changes: the
//! meeting's title, set by the owner or by a retried title call after the note was written, the
//! owner's own notes, or where the call's media files are.

use lifefs_core::{CallId, ClosedSet as _, JobEvent, JobKind, JobState, MeetingId};
use sqlx::PgConnection;

use super::chain::{is_held, lock_meeting};
use crate::jobs::row::{ErrorNote, JobRow, apply};
use crate::jobs::select_jobs;
use crate::{Result, clock};

/// Queues the meeting's finished or running render again on its current revision, inside the
/// caller's transaction. A running render loses its lease and runs again, so the note ends with
/// the new fact. A render still to run reads the new fact anyway. A held meeting queues nothing
/// (decision 53), and a failed render waits for its own retry.
pub(crate) async fn rerender_note_in(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<()> {
    let current = lock_meeting(&mut *connection, meeting).await?;
    if is_held(&mut *connection, meeting).await? {
        return Ok(());
    }
    let row: Option<JobRow> = select_jobs!(
        "WHERE meeting_id = $1 AND kind = $2 FOR UPDATE",
        meeting.as_uuid(),
        JobKind::RenderNote.as_str(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(());
    };
    let progress = row.progress()?;
    let is_stale = match progress.state.kind() {
        // A leased run may have read the old fact before this transaction.
        JobState::Succeeded | JobState::Leased => true,
        JobState::Queued | JobState::WaitingRetry | JobState::Failed | JobState::Cancelled => false,
    };
    if progress.input_revision == current && is_stale {
        let now = clock::now(&mut *connection).await?;
        apply(
            &mut *connection,
            &row,
            &JobEvent::OutputStale,
            now,
            ErrorNote::Clear,
        )
        .await?;
    }
    Ok(())
}

/// [`rerender_note_in`] for the meeting made from `call`. A call with no meeting yet queues
/// nothing: its first render reads the media record anyway.
pub(crate) async fn rerender_note_of_call_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<()> {
    match crate::calls::read::meeting_of(&mut *connection, call).await? {
        Some(meeting) => rerender_note_in(connection, meeting).await,
        None => Ok(()),
    }
}
