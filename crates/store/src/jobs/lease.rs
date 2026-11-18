//! Leases. A worker takes the oldest due job with `FOR UPDATE SKIP LOCKED`, so two workers never
//! take the same row. Every later write is fenced by job id, lease token and an unexpired lease:
//! a row that no longer matches means [`Error::LeaseLost`]. Lease length and renewal come from
//! core (`LEASE_DURATION` 2 min, `LEASE_RENEW_INTERVAL` 30 s, decision 25).

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet, Job, JobEvent, JobId, JobKind, LeaseToken, MeetingId, PipelineVersion, Recurrence,
    StepFailure,
};
use sqlx::PgConnection;

use super::row::{ErrorNote, JobRow, apply};
use super::{JobLease, select_jobs};
use crate::{Error, Result, Store, clock};

/// Candidates that end `Failed` on lease expiry are skipped; this bounds one call's work.
const MAX_CANDIDATES_PER_CALL: usize = 32;

impl Store {
    /// Leases the oldest due job: a queued job, a waiting job whose retry is due, or a leased
    /// job whose lease ran out (its worker died). `version` is this worker's pipeline version,
    /// recorded if an expired lease fails the job. Only jobs of `kinds`, the steps the caller
    /// can run, are leased; an empty set leases nothing.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn lease_next(
        &self,
        kinds: &[JobKind],
        version: &PipelineVersion,
    ) -> Result<Option<JobLease>> {
        if kinds.is_empty() {
            return Ok(None);
        }
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
        for _ in 0..MAX_CANDIDATES_PER_CALL {
            let mut transaction = self.pool.begin().await?;
            let now = clock::now(&mut transaction).await?;
            let now_db = clock::to_db(now, "now")?;
            let Some(row) = select_jobs!(
                "WHERE kind = ANY($2)
                   AND ((state IN ('queued', 'waiting_retry') AND run_after <= $1)
                        OR (state = 'leased' AND lease_expires_at <= $1))
                 ORDER BY run_after, id
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED",
                now_db,
                &kinds as &[&str],
            )
            .fetch_optional(&mut *transaction)
            .await?
            else {
                transaction.commit().await?;
                return Ok(None);
            };
            let leased = take(&mut transaction, row, now, version).await?;
            transaction.commit().await?;
            if let Some(lease) = leased {
                return Ok(Some(lease));
            }
        }
        Ok(None)
    }

    /// Extends the lease by `LEASE_DURATION` from now.
    ///
    /// # Errors
    /// Returns [`Error::LeaseLost`] when the lease no longer holds the job, and
    /// [`Error::Transition`] once the run passed `MAX_RUN_TIME`.
    pub async fn renew(&self, lease: &mut JobLease) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        let (row, now) = fenced(&mut transaction, lease).await?;
        let event = JobEvent::LeaseRenewed {
            lease: lease.token,
            at: now,
        };
        let progress = apply(&mut transaction, &row, &event, now, ErrorNote::Keep).await?;
        transaction.commit().await?;
        let Job::Leased { expires_at, .. } = progress.state else {
            return Err(Error::Corrupt {
                field: "renewed state",
            });
        };
        lease.expires_at = expires_at;
        Ok(())
    }

    /// Records the step as done and ends the lease.
    ///
    /// # Errors
    /// Returns [`Error::LeaseLost`] when the lease no longer holds the job.
    pub async fn succeed(&self, lease: &JobLease) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        let (row, now) = fenced(&mut transaction, lease).await?;
        let event = JobEvent::StepSucceeded { lease: lease.token };
        apply(&mut transaction, &row, &event, now, ErrorNote::Clear).await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Records a failed try and ends the lease. Core's schedules decide between a wait and
    /// `Failed`. `error_text` is stored to tell a repeated network fault; it is never logged.
    /// A network failure's recurrence is set here from the stored last error.
    ///
    /// # Errors
    /// Returns [`Error::LeaseLost`] when the lease no longer holds the job.
    pub async fn fail(
        &self,
        lease: &JobLease,
        failure: StepFailure,
        error_text: &str,
        version: &PipelineVersion,
    ) -> Result<Job> {
        let mut transaction = self.pool.begin().await?;
        let (row, now) = fenced(&mut transaction, lease).await?;
        let recurrence = if row.last_error.as_deref() == Some(error_text) {
            Recurrence::SameAsLast
        } else {
            Recurrence::New
        };
        let failure = match failure {
            StepFailure::Network {
                fault, progress, ..
            } => StepFailure::Network {
                fault,
                progress,
                recurrence,
            },
            StepFailure::Transient
            | StepFailure::ResourceHeld
            | StepFailure::OutOfRunTime
            | StepFailure::NeedsUser
            | StepFailure::NeedsCodeFix => failure,
        };
        let event = JobEvent::StepFailed {
            lease: lease.token,
            failure,
            pipeline_version: version.clone(),
            at: now,
        };
        let note = ErrorNote::Record(error_text);
        let progress = apply(&mut transaction, &row, &event, now, note).await?;
        transaction.commit().await?;
        Ok(progress.state)
    }

    /// Steps every lease that ran out without leasing the job, so job lists show the truth.
    /// Returns how many.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn expire_leases(&self, version: &PipelineVersion) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        let now = clock::now(&mut transaction).await?;
        let rows = select_jobs!(
            "WHERE state = 'leased' AND lease_expires_at <= $1 ORDER BY id FOR UPDATE SKIP LOCKED",
            clock::to_db(now, "now")?,
        )
        .fetch_all(&mut *transaction)
        .await?;
        let event = JobEvent::LeaseExpired {
            at: now,
            pipeline_version: version.clone(),
        };
        for row in &rows {
            apply(&mut transaction, row, &event, now, ErrorNote::Keep).await?;
        }
        transaction.commit().await?;
        Ok(u64::try_from(rows.len()).unwrap_or(u64::MAX))
    }
}

/// Brings a due row to `Queued` and leases it. `None` when lease expiry failed the job.
async fn take(
    connection: &mut PgConnection,
    row: JobRow,
    now: Timestamp,
    version: &PipelineVersion,
) -> Result<Option<JobLease>> {
    let catch_up = match row.progress()?.state {
        Job::Leased { .. } => Some(JobEvent::LeaseExpired {
            at: now,
            pipeline_version: version.clone(),
        }),
        Job::WaitingRetry { .. } => Some(JobEvent::RetryDue { at: now }),
        Job::Queued | Job::Succeeded | Job::Failed { .. } | Job::Cancelled => None,
    };
    let row = match catch_up {
        Some(event) => {
            let progress = apply(&mut *connection, &row, &event, now, ErrorNote::Keep).await?;
            if progress.state != Job::Queued {
                return Ok(None);
            }
            reread(&mut *connection, row.job_id()).await?
        }
        None => row,
    };
    let token = LeaseToken::mint();
    let event = JobEvent::LeaseTaken {
        lease: token,
        at: now,
    };
    let progress = apply(&mut *connection, &row, &event, now, ErrorNote::Keep).await?;
    let Job::Leased { expires_at, .. } = progress.state else {
        return Err(Error::Corrupt {
            field: "leased state",
        });
    };
    let attempt = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM job_transitions
           WHERE job_id = $1 AND cause = 'lease_taken'"#,
        row.id,
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(Some(JobLease {
        job: row.job_id(),
        attempt: u32::try_from(attempt).map_err(|_| Error::Corrupt { field: "attempt" })?,
        meeting: MeetingId::from_uuid(row.meeting_id),
        kind: row.kind()?,
        token,
        input_revision: progress.input_revision,
        expires_at,
    }))
}

async fn reread(connection: &mut PgConnection, job: JobId) -> Result<JobRow> {
    Ok(select_jobs!("WHERE id = $1", job.as_i64())
        .fetch_one(connection)
        .await?)
}

/// Locks the job if `lease` still holds it, and returns it with the transaction's time.
async fn fenced(connection: &mut PgConnection, lease: &JobLease) -> Result<(JobRow, Timestamp)> {
    let now = clock::now(&mut *connection).await?;
    let row = select_jobs!(
        "WHERE id = $1 AND state = 'leased' AND lease_token = $2 AND lease_expires_at > $3
         FOR UPDATE",
        lease.job.as_i64(),
        lease.token.as_uuid(),
        clock::to_db(now, "now")?,
    )
    .fetch_optional(connection)
    .await?
    .ok_or(Error::LeaseLost)?;
    Ok((row, now))
}
