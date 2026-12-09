//! A `jobs` row to and from core's `JobProgress`, and the one write path: `core::step`, then the
//! row update and a `job_transitions` row in the caller's transaction.

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet, FailureCause, FailureKind, InputRevision, Job, JobEvent, JobId, JobKind,
    JobProgress, JobState, LeaseToken, MeetingId, PipelineVersion, RetryCounts, WaitKind, step,
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::retry_schedule::{self, RetryDelayOverride};
use crate::{Error, Result, clock};

mod imported;

pub(crate) use imported::{ImportedJobRow, insert_imported};

/// Every `jobs` column the store reads. Queries list the columns in this order.
#[derive(Debug)]
pub(crate) struct JobRow {
    pub id: i64,
    pub meeting_id: Uuid,
    pub kind: String,
    pub state: String,
    pub input_revision: i64,
    pub lease_token: Option<Uuid>,
    pub leased_at: Option<OffsetDateTime>,
    pub lease_expires_at: Option<OffsetDateTime>,
    pub wait_kind: Option<String>,
    pub run_after: OffsetDateTime,
    pub failure_kind: Option<String>,
    pub failure_pipeline_version: Option<String>,
    pub failure_cause: Option<String>,
    pub transient_tries: i32,
    pub network_tries: i32,
    pub resource_held_tries: i32,
    pub out_of_run_time_tries: i32,
    pub lease_expiries: i32,
    pub last_error: Option<String>,
    pub updated_at: OffsetDateTime,
}

/// What a write does to `last_error`. A failure carries its cause: the job's own data says
/// whether the owner's edits refused it, so no reader parses the text.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ErrorNote<'a> {
    Keep,
    Record { text: &'a str, cause: FailureCause },
    Clear,
}

impl ErrorNote<'_> {
    /// The cause stored when this write leaves the job `Failed`. A failure no step reported,
    /// such as a lease that ran out too often, is a fault.
    fn failure_cause(self) -> FailureCause {
        match self {
            Self::Record { cause, .. } => cause,
            Self::Keep | Self::Clear => FailureCause::Fault,
        }
    }
}

impl JobRow {
    pub fn job_id(&self) -> JobId {
        JobId::from_i64(self.id)
    }

    pub fn meeting(&self) -> MeetingId {
        MeetingId::from_uuid(self.meeting_id)
    }

    pub fn kind(&self) -> Result<JobKind> {
        Ok(self.kind.parse()?)
    }

    /// Set while the state is `failed`.
    pub fn failure_cause(&self) -> Result<Option<FailureCause>> {
        self.failure_cause
            .as_deref()
            .map(|stored| stored.parse().map_err(Error::from))
            .transpose()
    }

    pub fn progress(&self) -> Result<JobProgress> {
        Ok(JobProgress {
            state: self.state()?,
            input_revision: InputRevision::from_i64(self.input_revision),
            retry_counts: RetryCounts {
                transient: count(self.transient_tries, "transient_tries")?,
                network: count(self.network_tries, "network_tries")?,
                resource_held: count(self.resource_held_tries, "resource_held_tries")?,
                out_of_run_time: count(self.out_of_run_time_tries, "out_of_run_time_tries")?,
                lease_expiries: count(self.lease_expiries, "lease_expiries")?,
            },
        })
    }

    fn state(&self) -> Result<Job> {
        let state: JobState = self.state.parse()?;
        Ok(match state {
            JobState::Queued => Job::Queued,
            JobState::Leased => Job::Leased {
                lease: LeaseToken::from_uuid(required(self.lease_token, "lease_token")?),
                leased_at: clock::from_db(required(self.leased_at, "leased_at")?, "leased_at")?,
                expires_at: clock::from_db(
                    required(self.lease_expires_at, "lease_expires_at")?,
                    "lease_expires_at",
                )?,
            },
            JobState::WaitingRetry => Job::WaitingRetry {
                wait: required(self.wait_kind.as_deref(), "wait_kind")?.parse()?,
                due_at: clock::from_db(self.run_after, "run_after")?,
            },
            JobState::Succeeded => Job::Succeeded,
            JobState::Failed => Job::Failed {
                kind: required(self.failure_kind.as_deref(), "failure_kind")?.parse()?,
                pipeline_version: PipelineVersion::parse(required(
                    self.failure_pipeline_version.as_deref(),
                    "failure_pipeline_version",
                )?)?,
            },
            JobState::Cancelled => Job::Cancelled,
        })
    }
}

fn required<T>(value: Option<T>, field: &'static str) -> Result<T> {
    value.ok_or(Error::Corrupt { field })
}

fn count(stored: i32, field: &'static str) -> Result<u32> {
    u32::try_from(stored).map_err(|_| Error::Corrupt { field })
}

fn stored_count(count: u32) -> Result<i32> {
    i32::try_from(count).map_err(|_| Error::Invalid {
        field: "retry count",
        reason: "above the stored range",
    })
}

/// The retry counters as stored.
struct StoredCounts {
    transient: i32,
    network: i32,
    resource_held: i32,
    out_of_run_time: i32,
    lease_expiries: i32,
}

impl StoredCounts {
    fn new(counts: RetryCounts) -> Result<Self> {
        Ok(Self {
            transient: stored_count(counts.transient)?,
            network: stored_count(counts.network)?,
            resource_held: stored_count(counts.resource_held)?,
            out_of_run_time: stored_count(counts.out_of_run_time)?,
            lease_expiries: stored_count(counts.lease_expiries)?,
        })
    }
}

/// The state columns of one `JobProgress`.
struct StateColumns {
    lease_token: Option<Uuid>,
    leased_at: Option<OffsetDateTime>,
    lease_expires_at: Option<OffsetDateTime>,
    wait_kind: Option<WaitKind>,
    run_after: OffsetDateTime,
    failure_kind: Option<FailureKind>,
    failure_pipeline_version: Option<String>,
}

fn state_columns(
    job: &Job,
    run_after: OffsetDateTime,
    now: Timestamp,
    retry_delay: Option<RetryDelayOverride>,
) -> Result<StateColumns> {
    let mut columns = StateColumns {
        lease_token: None,
        leased_at: None,
        lease_expires_at: None,
        wait_kind: None,
        run_after,
        failure_kind: None,
        failure_pipeline_version: None,
    };
    match job {
        Job::Queued => columns.run_after = clock::to_db(now, "run_after")?,
        Job::Leased {
            lease,
            leased_at,
            expires_at,
        } => {
            columns.lease_token = Some(lease.as_uuid());
            columns.leased_at = Some(clock::to_db(*leased_at, "leased_at")?);
            columns.lease_expires_at = Some(clock::to_db(*expires_at, "lease_expires_at")?);
        }
        Job::WaitingRetry { wait, due_at } => {
            columns.wait_kind = Some(*wait);
            columns.run_after = retry_schedule::run_after(
                clock::to_db(*due_at, "run_after")?,
                run_after,
                now,
                retry_delay,
            )?;
        }
        Job::Failed {
            kind,
            pipeline_version,
        } => {
            columns.failure_kind = Some(*kind);
            columns.failure_pipeline_version = Some(pipeline_version.as_str().to_owned());
        }
        Job::Succeeded | Job::Cancelled => {}
    }
    Ok(columns)
}

/// Applies `event` to the locked row through `core::step`, writes the new row and its
/// transition, and returns the new progress. The caller holds the row lock and commits.
pub(crate) async fn apply(
    connection: &mut PgConnection,
    row: &JobRow,
    event: &JobEvent,
    now: Timestamp,
    error_note: ErrorNote<'_>,
) -> Result<JobProgress> {
    apply_with_retry_delay(connection, row, event, now, error_note, None).await
}

/// [`apply`] where a new wait takes the dev-run `retry_delay` in place of the schedule's.
pub(crate) async fn apply_with_retry_delay(
    connection: &mut PgConnection,
    row: &JobRow,
    event: &JobEvent,
    now: Timestamp,
    error_note: ErrorNote<'_>,
    retry_delay: Option<RetryDelayOverride>,
) -> Result<JobProgress> {
    let current = row.progress()?;
    let next = step(&current, event)?;
    let last_error = match error_note {
        ErrorNote::Keep => row.last_error.as_deref(),
        ErrorNote::Record { text, .. } => Some(text),
        ErrorNote::Clear => None,
    };
    let failure_cause = error_note.failure_cause();
    let write = ProgressWrite {
        now,
        last_error,
        failure_cause,
        retry_delay,
    };
    write_progress(&mut *connection, row, &next, &write).await?;
    let at = clock::to_db(now, "now")?;
    sqlx::query!(
        "INSERT INTO job_transitions (job_id, at, from_state, to_state, cause, event, input_revision)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        row.id,
        at,
        current.state.kind().as_str(),
        next.state.kind().as_str(),
        event.kind().as_str(),
        serde_json::to_value(event)?,
        next.input_revision.as_i64(),
    )
    .execute(&mut *connection)
    .await?;
    Ok(next)
}

/// Writes an imported state to a fresh row without an event.
pub(crate) async fn overwrite(
    connection: &mut PgConnection,
    row: &JobRow,
    progress: &JobProgress,
) -> Result<()> {
    let now = clock::now(&mut *connection).await?;
    let write = ProgressWrite {
        now,
        last_error: row.last_error.as_deref(),
        failure_cause: FailureCause::Fault,
        retry_delay: None,
    };
    write_progress(connection, row, progress, &write).await
}

/// What a row write sets besides the new progress.
struct ProgressWrite<'a> {
    now: Timestamp,
    last_error: Option<&'a str>,
    /// Stored only when the new state is `Failed`.
    failure_cause: FailureCause,
    retry_delay: Option<RetryDelayOverride>,
}

async fn write_progress(
    connection: &mut PgConnection,
    row: &JobRow,
    next: &JobProgress,
    write: &ProgressWrite<'_>,
) -> Result<()> {
    let ProgressWrite {
        now,
        last_error,
        failure_cause,
        retry_delay,
    } = *write;
    let columns = state_columns(&next.state, row.run_after, now, retry_delay)?;
    let state = next.state.kind().as_str();
    let wait_kind = columns.wait_kind.map(WaitKind::as_str);
    let failure_kind = columns.failure_kind.map(FailureKind::as_str);
    // Set in the statement that fails the job, so a failed row never lacks its cause.
    let failure_cause = columns.failure_kind.map(|_| failure_cause.as_str());
    sqlx::query!(
        "UPDATE jobs SET state = $2, input_revision = $3, lease_token = $4, leased_at = $5,
             lease_expires_at = $6, wait_kind = $7, run_after = $8, failure_kind = $9,
             failure_pipeline_version = $10, failure_cause = $11
         WHERE id = $1",
        row.id,
        state,
        next.input_revision.as_i64(),
        columns.lease_token,
        columns.leased_at,
        columns.lease_expires_at,
        wait_kind,
        columns.run_after,
        failure_kind,
        columns.failure_pipeline_version,
        failure_cause,
    )
    .execute(&mut *connection)
    .await?;
    write_counters(connection, row.id, next.retry_counts, last_error, now).await
}

/// The second half of a row write, split from the state columns to keep each query small.
async fn write_counters(
    connection: &mut PgConnection,
    id: i64,
    counts: RetryCounts,
    last_error: Option<&str>,
    now: Timestamp,
) -> Result<()> {
    let counts = StoredCounts::new(counts)?;
    let at = clock::to_db(now, "now")?;
    sqlx::query!(
        "UPDATE jobs SET transient_tries = $2, network_tries = $3, resource_held_tries = $4,
             out_of_run_time_tries = $5, lease_expiries = $6, last_error = $7, updated_at = $8
         WHERE id = $1",
        id,
        counts.transient,
        counts.network,
        counts.resource_held,
        counts.out_of_run_time,
        counts.lease_expiries,
        last_error,
        at,
    )
    .execute(connection)
    .await?;
    Ok(())
}
