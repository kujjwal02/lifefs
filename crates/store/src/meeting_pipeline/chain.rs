//! The chain writes inside one transaction: lock a meeting, submit an input, queue a job on a
//! revision.

use lifefs_core::{
    ClosedSet, InputRevision, Job, JobEvent, JobId, JobKind, JobProgress, JobState, MeetingId,
};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Resubmit, Submission};
use crate::jobs::row::{ErrorNote, JobRow, apply};
use crate::jobs::select_jobs;
use crate::{Error, JobChange, Result, clock};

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
    record_revision(connection, meeting, revision, &ids).await?;
    if is_held(connection, meeting).await? {
        return Ok(Submission::Held(revision));
    }
    queue_on(connection, meeting, JobKind::Transcribe, revision).await?;
    Ok(Submission::Revised(revision))
}

/// Stores `ids` as the meeting's input at `revision` and makes it the current one.
async fn record_revision(
    connection: &mut PgConnection,
    meeting: MeetingId,
    revision: InputRevision,
    ids: &[Uuid],
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO meeting_inputs (meeting_id, input_revision, observation_ids)
         VALUES ($1, $2, $3)",
        meeting.as_uuid(),
        revision.as_i64(),
        ids,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE meetings SET input_revision = $2 WHERE id = $1",
        meeting.as_uuid(),
        revision.as_i64(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The job that holds the meeting, when a person's cancel holds it: a cancelled job on the
/// newest revision any job of the meeting reached. The `meeting_holds` view owns the rule, so
/// the tray's note state reads the same one.
async fn hold_head(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Option<(JobId, InputRevision)>> {
    let head = sqlx::query!(
        r#"SELECT job_id AS "job_id!", input_revision AS "input_revision!"
           FROM meeting_holds WHERE meeting_id = $1"#,
        meeting.as_uuid(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(head.map(|head| {
        (
            JobId::from_i64(head.job_id),
            InputRevision::from_i64(head.input_revision),
        )
    }))
}

pub(super) async fn is_held(connection: &mut PgConnection, meeting: MeetingId) -> Result<bool> {
    Ok(hold_head(connection, meeting).await?.is_some())
}

/// A person's cancel, under the meeting lock. Cancel is per meeting (decision 53): the job and
/// every queued, leased or waiting job of its meeting, on any revision, take `CancelRequested`,
/// so no chain runs on, a worker on any of them loses its lease, and new input waits for a
/// person's retry.
pub(super) async fn cancel(connection: &mut PgConnection, job: JobId) -> Result<JobChange> {
    let meeting = meeting_of(connection, job).await?;
    lock_meeting(connection, meeting).await?;
    let row = locked_job(connection, job).await?;
    let before = row.progress()?;
    let now = clock::now(&mut *connection).await?;
    let event = JobEvent::CancelRequested;
    apply(&mut *connection, &row, &event, now, ErrorNote::Keep).await?;
    let active: Vec<JobRow> = select_jobs!(
        "WHERE meeting_id = $1 AND id <> $2 AND state IN ('queued', 'leased', 'waiting_retry')
         ORDER BY id FOR UPDATE",
        meeting.as_uuid(),
        job.as_i64(),
    )
    .fetch_all(&mut *connection)
    .await?;
    for other in &active {
        apply(&mut *connection, other, &event, now, ErrorNote::Keep).await?;
    }
    let after = locked_job(connection, job).await?.progress()?;
    Ok(JobChange { job, before, after })
}

/// A person's retry of a stopped job, under the meeting lock. The retry of any cancelled job
/// of a held meeting releases the hold: when input arrived during the hold, the chain restarts
/// on the newest input from its first step, and the cancelled jobs move forward when the chain
/// reaches them; otherwise the job that holds the meeting takes `ManualRetry`. Any other
/// stopped job takes `ManualRetry` on its own revision.
pub(super) async fn retry(connection: &mut PgConnection, job: JobId) -> Result<JobChange> {
    let meeting = meeting_of(connection, job).await?;
    let current = lock_meeting(connection, meeting).await?;
    let row = locked_job(connection, job).await?;
    let before = row.progress()?;
    let now = clock::now(&mut *connection).await?;
    let held_by = match before.state {
        Job::Cancelled => hold_head(connection, meeting).await?,
        Job::Queued
        | Job::Leased { .. }
        | Job::WaitingRetry { .. }
        | Job::Succeeded
        | Job::Failed { .. } => None,
    };
    match held_by {
        Some((_, revision)) if revision < current => {
            queue_on(connection, meeting, JobKind::Transcribe, current).await?;
        }
        Some((head, _)) => {
            let head = locked_job(connection, head).await?;
            apply(
                &mut *connection,
                &head,
                &JobEvent::ManualRetry,
                now,
                ErrorNote::Keep,
            )
            .await?;
        }
        None => {
            apply(
                &mut *connection,
                &row,
                &JobEvent::ManualRetry,
                now,
                ErrorNote::Keep,
            )
            .await?;
        }
    }
    let after = locked_job(connection, job).await?.progress()?;
    Ok(JobChange { job, before, after })
}

async fn meeting_of(connection: &mut PgConnection, job: JobId) -> Result<MeetingId> {
    let meeting = sqlx::query_scalar!("SELECT meeting_id FROM jobs WHERE id = $1", job.as_i64())
        .fetch_optional(&mut *connection)
        .await?
        .ok_or(Error::JobNotFound(job))?;
    Ok(MeetingId::from_uuid(meeting))
}

async fn locked_job(connection: &mut PgConnection, job: JobId) -> Result<JobRow> {
    select_jobs!("WHERE id = $1 FOR UPDATE", job.as_i64())
        .fetch_optional(connection)
        .await?
        .ok_or(Error::JobNotFound(job))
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
