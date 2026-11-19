//! One job row per (meeting, step) (decision 24), driven only through `core::step`. Rows are
//! never deleted; every accepted step adds a `job_transitions` row.
//!
//! The store does not know the pipeline order: [`Store::lease_next`] takes any due job, and
//! orchestration adds the next step's job after a success.

mod lease;
mod recent;
pub(crate) mod row;

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet, InputRevision, JobEvent, JobEventKind, JobId, JobKind, JobProgress, JobState,
    LeaseToken, MeetingId, PipelineVersion,
};
use sqlx::PgConnection;

use crate::{Error, Recorded, Result, Store, clock};
use row::{ErrorNote, JobRow, apply};

const MAX_LIST_LIMIT: u32 = 1000;

/// Selects every [`JobRow`] column, then `$tail` (a string literal) with its arguments.
macro_rules! select_jobs {
    ($tail:literal $(, $argument:expr)* $(,)?) => {
        sqlx::query_as!(
            $crate::jobs::row::JobRow,
            "SELECT id, meeting_id, kind, state, input_revision, lease_token, leased_at,
                    lease_expires_at, wait_kind, run_after, failure_kind, failure_pipeline_version,
                    transient_tries, network_tries, resource_held_tries, out_of_run_time_tries,
                    lease_expiries, last_error, updated_at
             FROM jobs " + $tail
            $(, $argument)*
        )
    };
}
pub(crate) use select_jobs;

/// A held lease. Every write with it is fenced: once the lease expires or another event takes
/// the job, the write fails with [`Error::LeaseLost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLease {
    pub job: JobId,
    /// Leases taken on this job so far, this one included. Starts at 1.
    pub attempt: u32,
    pub meeting: MeetingId,
    pub kind: JobKind,
    pub token: LeaseToken,
    pub input_revision: InputRevision,
    pub expires_at: Timestamp,
}

/// An event a person or the CLI sends to a job outside any lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlEvent {
    ManualRetry,
    UserActed,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSummary {
    pub job: JobId,
    pub meeting: MeetingId,
    pub kind: JobKind,
    pub progress: JobProgress,
    pub updated_at: Timestamp,
    /// The text of the last failure. For display only; never logged.
    pub last_error: Option<String>,
}

/// Which jobs [`Store::list_jobs`] returns. An absent field matches every value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobFilter {
    pub state: Option<JobState>,
    pub kind: Option<JobKind>,
    /// Most rows, 1 to 1000.
    pub limit: u32,
}

/// A job before and after one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobChange {
    pub job: JobId,
    pub before: JobProgress,
    pub after: JobProgress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTransition {
    pub at: Timestamp,
    pub from: JobState,
    pub to: JobState,
    pub cause: JobEventKind,
    pub event: JobEvent,
}

impl Store {
    /// Adds the job for one step of a meeting with the given progress: `JobProgress::queued`
    /// for new work, any state for an import. An existing (meeting, step) job is left as it is.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when the write fails, for one when the meeting is missing.
    pub async fn add_job(
        &self,
        meeting: MeetingId,
        kind: JobKind,
        progress: &JobProgress,
    ) -> Result<Recorded<JobId>> {
        let mut transaction = self.pool.begin().await?;
        let inserted = sqlx::query_scalar!(
            "INSERT INTO jobs (meeting_id, kind, state, input_revision)
             VALUES ($1, $2, 'queued', $3)
             ON CONFLICT (meeting_id, kind) DO NOTHING
             RETURNING id",
            meeting.as_uuid(),
            kind.as_str(),
            progress.input_revision.as_i64(),
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(id) = inserted else {
            let id = sqlx::query_scalar!(
                "SELECT id FROM jobs WHERE meeting_id = $1 AND kind = $2",
                meeting.as_uuid(),
                kind.as_str(),
            )
            .fetch_one(&mut *transaction)
            .await?;
            return Ok(Recorded::Existing(JobId::from_i64(id)));
        };
        if *progress != JobProgress::queued(progress.input_revision) {
            write_imported(&mut transaction, id, progress).await?;
        }
        transaction.commit().await?;
        Ok(Recorded::Inserted(JobId::from_i64(id)))
    }

    /// Sends a person's event to a job.
    ///
    /// # Errors
    /// Returns [`Error::JobNotFound`], or [`Error::Transition`] when the job's state does not
    /// take the event, such as a manual retry of a job that has not failed.
    pub async fn send(&self, job: JobId, event: ControlEvent) -> Result<JobChange> {
        let event = match event {
            // A retry may restart the meeting's chain, and a cancel holds the whole meeting:
            // both are the meeting pipeline's.
            ControlEvent::ManualRetry => return Ok(self.retry_job(job).await?.asked),
            ControlEvent::Cancel => return self.cancel_job(job).await,
            ControlEvent::UserActed => JobEvent::UserActed,
        };
        self.apply_to(job, &event).await
    }

    /// A newer capture of the meeting: every job of it starts over on `revision`. A worker on
    /// the old revision loses its lease. A cancelled job starts over as well: this skips the
    /// meeting pipeline's hold, so only tools that mean to override a cancel call it.
    ///
    /// # Errors
    /// Returns [`Error::Transition`] when `revision` is not newer than a job's.
    pub async fn revise_input(&self, meeting: MeetingId, revision: InputRevision) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let rows = select_jobs!(
            "WHERE meeting_id = $1 ORDER BY id FOR UPDATE",
            meeting.as_uuid()
        )
        .fetch_all(&mut *transaction)
        .await?;
        let event = JobEvent::InputRevised { revision };
        for row in &rows {
            apply(&mut transaction, row, &event, now, ErrorNote::Clear).await?;
        }
        transaction.commit().await?;
        Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
    }

    /// The server started with `version`: every `NeedsCodeFix` job from another version is
    /// queued again (decision 18). Returns how many.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when a write fails.
    pub async fn deploy(&self, version: &PipelineVersion) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let rows = select_jobs!(
            "WHERE state = 'failed' AND failure_kind = 'needs_code_fix'
               AND failure_pipeline_version <> $1
             ORDER BY id FOR UPDATE",
            version.as_str(),
        )
        .fetch_all(&mut *transaction)
        .await?;
        let event = JobEvent::PipelineDeployed {
            version: version.clone(),
        };
        for row in &rows {
            apply(&mut transaction, row, &event, now, ErrorNote::Keep).await?;
        }
        transaction.commit().await?;
        Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
    }

    /// One job.
    ///
    /// # Errors
    /// Returns [`Error::JobNotFound`] or a stored-value error.
    pub async fn job(&self, job: JobId) -> Result<JobSummary> {
        let row = select_jobs!("WHERE id = $1", job.as_i64())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::JobNotFound(job))?;
        summary(&row)
    }

    /// Jobs matching `filter`, oldest change first.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for a limit outside 1 to 1000, [`Error::Database`] or a
    /// stored-value error.
    pub async fn list_jobs(&self, filter: JobFilter) -> Result<Vec<JobSummary>> {
        if filter.limit == 0 || filter.limit > MAX_LIST_LIMIT {
            return Err(Error::Invalid {
                field: "limit",
                reason: "outside 1 to 1000",
            });
        }
        let rows = select_jobs!(
            "WHERE ($1::text IS NULL OR state = $1) AND ($2::text IS NULL OR kind = $2)
             ORDER BY updated_at, id LIMIT $3",
            filter.state.map(JobState::as_str),
            filter.kind.map(JobKind::as_str),
            i64::from(filter.limit),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(summary).collect()
    }

    /// Queues every failed job again (decision 18), of one step or of all. Returns each job's
    /// state before and after.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn retry_failed(&self, kind: Option<JobKind>) -> Result<Vec<JobChange>> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let rows = select_jobs!(
            "WHERE state = 'failed' AND ($1::text IS NULL OR kind = $1) ORDER BY id FOR UPDATE",
            kind.map(JobKind::as_str),
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut changes = Vec::with_capacity(rows.len());
        for row in &rows {
            let before = row.progress()?;
            let after = apply(
                &mut transaction,
                row,
                &JobEvent::ManualRetry,
                now,
                ErrorNote::Keep,
            )
            .await?;
            changes.push(JobChange {
                job: row.job_id(),
                before,
                after,
            });
        }
        transaction.commit().await?;
        Ok(changes)
    }

    /// Every transition of one job, oldest first.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn job_history(&self, job: JobId) -> Result<Vec<JobTransition>> {
        let rows = sqlx::query!(
            "SELECT at, from_state, to_state, cause, event FROM job_transitions
             WHERE job_id = $1 ORDER BY id",
            job.as_i64(),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(JobTransition {
                    at: clock::from_db(row.at, "at")?,
                    from: row.from_state.parse()?,
                    to: row.to_state.parse()?,
                    cause: row.cause.parse()?,
                    event: serde_json::from_value(row.event)?,
                })
            })
            .collect()
    }

    async fn apply_to(&self, job: JobId, event: &JobEvent) -> Result<JobChange> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let row = select_jobs!("WHERE id = $1 FOR UPDATE", job.as_i64())
            .fetch_optional(&mut *transaction)
            .await?
            .ok_or(Error::JobNotFound(job))?;
        let before = row.progress()?;
        let after = apply(&mut transaction, &row, event, now, ErrorNote::Keep).await?;
        transaction.commit().await?;
        Ok(JobChange { job, before, after })
    }
}

pub(crate) fn summary(row: &JobRow) -> Result<JobSummary> {
    Ok(JobSummary {
        job: row.job_id(),
        meeting: row.meeting(),
        kind: row.kind()?,
        progress: row.progress()?,
        updated_at: clock::from_db(row.updated_at, "updated_at")?,
        last_error: row.last_error.clone(),
    })
}

/// Writes an imported state straight to the new row. Not a transition: no event caused it, so
/// `job_transitions` starts at the next real event.
async fn write_imported(
    connection: &mut PgConnection,
    id: i64,
    progress: &JobProgress,
) -> Result<()> {
    let row = select_jobs!("WHERE id = $1", id)
        .fetch_one(&mut *connection)
        .await?;
    row::overwrite(connection, &row, progress).await
}
