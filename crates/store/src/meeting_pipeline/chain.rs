//! The chain writes inside one transaction: lock a meeting, submit an input, queue a job on a
//! revision.

use lifefs_core::{ClosedSet, InputRevision, JobEvent, JobKind, JobProgress, JobState, MeetingId};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Resubmit, Submission};
use crate::jobs::row::{ErrorNote, JobRow, apply};
use crate::jobs::select_jobs;
use crate::{Error, Result, clock};

/// Locks the meeting row so two submissions or advances of one meeting run one after the
/// other, and returns its current revision.
pub(super) async fn lock_meeting(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<InputRevision> {
    let revision = sqlx::query_scalar!(
        "SELECT input_revision FROM meetings WHERE id = $1 FOR UPDATE",
        meeting.as_uuid()
    )
    .fetch_optional(connection)
    .await?
    .ok_or(Error::MeetingNotFound(meeting))?;
    Ok(InputRevision::from_i64(revision))
}

/// [`Store::submit_input`] inside the caller's transaction, for the call book, which submits in
/// the transaction that ends the call.
pub(crate) async fn submit_input_in(
    connection: &mut PgConnection,
    meeting: MeetingId,
    mut ids: Vec<Uuid>,
    resubmit: Resubmit,
) -> Result<Submission> {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(Error::Invalid {
            field: "observations",
            reason: "a meeting input needs at least one observation",
        });
    }
    submit(connection, meeting, Some(&ids), resubmit).await
}

/// `ids` `None` resubmits the current set.
pub(super) async fn submit(
    connection: &mut PgConnection,
    meeting: MeetingId,
    ids: Option<&[Uuid]>,
    resubmit: Resubmit,
) -> Result<Submission> {
    let current = lock_meeting(connection, meeting).await?;
    let latest = sqlx::query!(
        "SELECT input_revision, observation_ids FROM meeting_inputs
         WHERE meeting_id = $1 ORDER BY input_revision DESC LIMIT 1",
        meeting.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let ids: Vec<Uuid> = match (ids, &latest) {
        (Some(ids), _) => ids.to_vec(),
        (None, Some(latest)) => latest.observation_ids.clone(),
        (None, None) => {
            return Err(Error::Invalid {
                field: "observations",
                reason: "the meeting has no input to run again",
            });
        }
    };
    let is_same_set = latest
        .as_ref()
        .is_some_and(|latest| latest.observation_ids == ids);
    if is_same_set && resubmit == Resubmit::WhenChanged {
        return Ok(Submission::Unchanged(current));
    }
    let highest_job_revision = sqlx::query_scalar!(
        "SELECT max(input_revision) FROM jobs WHERE meeting_id = $1",
        meeting.as_uuid(),
    )
    .fetch_one(&mut *connection)
    .await?;
    // A meeting's first input keeps the revision the meeting was made with; later ones go past
    // every revision a job has seen, so `InputRevised` always moves forward.
    let is_first_run = latest.is_none() && highest_job_revision.is_none();
    let revision = if is_first_run {
        current
    } else {
        let highest = highest_job_revision
            .unwrap_or(0)
            .max(current.as_i64())
            .max(latest.as_ref().map_or(0, |latest| latest.input_revision));
        InputRevision::from_i64(highest + 1)
    };
    sqlx::query!(
        "INSERT INTO meeting_inputs (meeting_id, input_revision, observation_ids)
         VALUES ($1, $2, $3)",
        meeting.as_uuid(),
        revision.as_i64(),
        &ids,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE meetings SET input_revision = $2 WHERE id = $1",
        meeting.as_uuid(),
        revision.as_i64(),
    )
    .execute(&mut *connection)
    .await?;
    queue_on(connection, meeting, JobKind::Transcribe, revision).await?;
    Ok(Submission::Revised(revision))
}

pub(super) enum Queue {
    Queued,
    Pending,
    Done,
    Cancelled,
}

/// Puts the meeting's `kind` job on `revision`: adds it, or moves an older one forward.
pub(super) async fn queue_on(
    connection: &mut PgConnection,
    meeting: MeetingId,
    kind: JobKind,
    revision: InputRevision,
) -> Result<Queue> {
    let row: Option<JobRow> = select_jobs!(
        "WHERE meeting_id = $1 AND kind = $2 FOR UPDATE",
        meeting.as_uuid(),
        kind.as_str(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        let progress = JobProgress::queued(revision);
        sqlx::query!(
            "INSERT INTO jobs (meeting_id, kind, state, input_revision) VALUES ($1, $2, 'queued', $3)",
            meeting.as_uuid(),
            kind.as_str(),
            progress.input_revision.as_i64(),
        )
        .execute(&mut *connection)
        .await?;
        return Ok(Queue::Queued);
    };
    let progress = row.progress()?;
    if progress.input_revision < revision {
        if progress.state.kind() == JobState::Cancelled {
            return Ok(Queue::Cancelled);
        }
        let now = clock::now(&mut *connection).await?;
        let event = JobEvent::InputRevised { revision };
        apply(&mut *connection, &row, &event, now, ErrorNote::Clear).await?;
        return Ok(Queue::Queued);
    }
    Ok(match progress.state.kind() {
        JobState::Queued | JobState::Leased | JobState::WaitingRetry => Queue::Pending,
        JobState::Succeeded | JobState::Failed => Queue::Done,
        JobState::Cancelled => Queue::Cancelled,
    })
}
