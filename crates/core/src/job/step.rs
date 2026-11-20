//! The pure transition function for [`Job`]. No IO, no clock: time comes in with the event.

use jiff::{SignedDuration, Timestamp};

use super::retry::{
    LEASE_DURATION, MAX_LEASE_EXPIRIES, MAX_RUN_TIME, RetryCounts, RetryDecision, next_retry,
};
use super::table::is_legal;
use super::{FailureKind, Job, JobEvent, JobEventKind, JobProgress, JobState};
use crate::{InputRevision, LeaseToken, PipelineVersion};

/// An event that does not apply to the job as it stands. Names the state and the event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("job event {event} is not legal in state {from}: {reason}")]
pub struct JobTransitionError {
    pub from: JobState,
    pub event: JobEventKind,
    pub reason: Rejection,
}

/// Why `step` refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    #[error("the transition table has no such move")]
    NotInTable,
    /// The sender's lease no longer holds the job: it expired, or a newer input or a cancel
    /// took the job away. The sender must stop and record nothing.
    #[error("the lease is not the one that holds the job")]
    StaleLease,
    #[error("the lease expired before this renewal")]
    LeaseLapsed,
    #[error("the run passed its maximum run time, so the lease is not renewed")]
    RunTimeOver,
    #[error("the lease has not expired yet")]
    LeaseStillValid,
    #[error("the retry is not due yet")]
    RetryNotDue,
    #[error("the input revision is not newer than the job's")]
    RevisionNotNewer,
    #[error("the failure kind does not take this event")]
    WrongFailureKind,
    #[error("the job failed on this pipeline version already")]
    SameVersion,
}

/// Applies `event` to the job row `current` and returns the row to write. The caller writes it
/// and one `job_transitions` row in the same transaction.
///
/// # Errors
/// Returns [`JobTransitionError`] when the move is missing from
/// [`JOB_TRANSITIONS`](super::JOB_TRANSITIONS) or a guard fails, such as an event from a stale
/// lease or a retry that is not due.
pub fn step(current: &JobProgress, event: &JobEvent) -> Result<JobProgress, JobTransitionError> {
    let refuse = |reason| JobTransitionError {
        from: current.state.kind(),
        event: event.kind(),
        reason,
    };
    let next = propose(current, event).map_err(refuse)?;
    if !is_legal(current.state.kind(), event.kind(), next.state.kind()) {
        return Err(refuse(Rejection::NotInTable));
    }
    Ok(next)
}

fn propose(current: &JobProgress, event: &JobEvent) -> Result<JobProgress, Rejection> {
    match event {
        JobEvent::LeaseTaken { lease, at } => take_lease(current, *lease, *at),
        JobEvent::LeaseRenewed { lease, at } => renew(current, *lease, *at),
        JobEvent::LeaseExpired {
            at,
            pipeline_version,
        } => expire(current, *at, pipeline_version),
        JobEvent::StepSucceeded { lease } => {
            holding_lease(current, *lease)?;
            Ok(JobProgress {
                retry_counts: RetryCounts::NONE,
                ..with_state(current, Job::Succeeded)
            })
        }
        JobEvent::StepFailed {
            lease,
            failure,
            pipeline_version,
            at,
        } => {
            holding_lease(current, *lease)?;
            let decision = next_retry(*failure, current.retry_counts);
            Ok(after_failure(current, decision, pipeline_version, *at))
        }
        JobEvent::RetryDue { at } => {
            let Job::WaitingRetry { due_at, .. } = current.state else {
                return Err(Rejection::NotInTable);
            };
            if *at < due_at {
                return Err(Rejection::RetryNotDue);
            }
            Ok(with_state(current, Job::Queued))
        }
        JobEvent::InputRevised { revision } => revise(current, *revision),
        JobEvent::PipelineDeployed { version } => redeploy(current, version),
        // Same revision, counters back at zero: the step runs once more on the input it had. A
        // leased run may have read the old fact already, so it loses its lease, as with new input.
        JobEvent::OutputStale => match current.state {
            Job::Succeeded | Job::Leased { .. } => Ok(fresh(current.input_revision)),
            Job::Queued
            | Job::WaitingRetry { .. }
            | Job::Failed { .. }
            | Job::Cancelled => Err(Rejection::NotInTable),
        },
        JobEvent::UserActed => requeue_failed(current, Some(FailureKind::NeedsUser)),
        JobEvent::ManualRetry => requeue_stopped(current),
        JobEvent::CancelRequested => Ok(with_state(current, Job::Cancelled)),
    }
}

fn take_lease(
    current: &JobProgress,
    lease: LeaseToken,
    at: Timestamp,
) -> Result<JobProgress, Rejection> {
    let Job::Queued = current.state else {
        return Err(Rejection::NotInTable);
    };
    let expires_at = after(at, LEASE_DURATION);
    Ok(with_state(
        current,
        Job::Leased {
            lease,
            leased_at: at,
            expires_at,
        },
    ))
}

fn expire(
    current: &JobProgress,
    at: Timestamp,
    pipeline_version: &PipelineVersion,
) -> Result<JobProgress, Rejection> {
    let Job::Leased { expires_at, .. } = current.state else {
        return Err(Rejection::NotInTable);
    };
    if at < expires_at {
        return Err(Rejection::LeaseStillValid);
    }
    let lease_expiries = current.retry_counts.lease_expiries.saturating_add(1);
    let retry_counts = RetryCounts {
        lease_expiries,
        ..current.retry_counts
    };
    let state = if lease_expiries > MAX_LEASE_EXPIRIES {
        Job::Failed {
            kind: FailureKind::NeedsCodeFix,
            pipeline_version: pipeline_version.clone(),
        }
    } else {
        Job::Queued
    };
    Ok(JobProgress {
        state,
        retry_counts,
        ..current.clone()
    })
}

fn renew(
    current: &JobProgress,
    lease: LeaseToken,
    at: Timestamp,
) -> Result<JobProgress, Rejection> {
    let Job::Leased {
        lease: held,
        leased_at,
        expires_at,
    } = current.state
    else {
        return Err(Rejection::NotInTable);
    };
    if held != lease {
        return Err(Rejection::StaleLease);
    }
    if at >= expires_at {
        return Err(Rejection::LeaseLapsed);
    }
    if at >= after(leased_at, MAX_RUN_TIME) {
        return Err(Rejection::RunTimeOver);
    }
    Ok(with_state(
        current,
        Job::Leased {
            lease,
            leased_at,
            expires_at: after(at, LEASE_DURATION),
        },
    ))
}

fn after_failure(
    current: &JobProgress,
    decision: RetryDecision,
    pipeline_version: &PipelineVersion,
    at: Timestamp,
) -> JobProgress {
    match decision {
        RetryDecision::Wait {
            wait,
            delay,
            counts,
        } => JobProgress {
            retry_counts: counts,
            ..with_state(
                current,
                Job::WaitingRetry {
                    wait,
                    due_at: after(at, delay),
                },
            )
        },
        RetryDecision::Fail(kind) => with_state(
            current,
            Job::Failed {
                kind,
                pipeline_version: pipeline_version.clone(),
            },
        ),
    }
}

fn revise(current: &JobProgress, revision: InputRevision) -> Result<JobProgress, Rejection> {
    if revision <= current.input_revision {
        return Err(Rejection::RevisionNotNewer);
    }
    Ok(fresh(revision))
}

fn redeploy(current: &JobProgress, version: &PipelineVersion) -> Result<JobProgress, Rejection> {
    let Job::Failed {
        kind,
        pipeline_version,
    } = &current.state
    else {
        return Err(Rejection::NotInTable);
    };
    if *kind != FailureKind::NeedsCodeFix {
        return Err(Rejection::WrongFailureKind);
    }
    // Versions are labels, not ordered numbers, and a deploy only moves forward, so any other
    // version is the newer one.
    if pipeline_version == version {
        return Err(Rejection::SameVersion);
    }
    Ok(fresh(current.input_revision))
}

/// Queues a failed job again. `wanted` limits it to one failure kind; `None` takes any, as a
/// manual retry does (decision 18).
fn requeue_failed(
    current: &JobProgress,
    wanted: Option<FailureKind>,
) -> Result<JobProgress, Rejection> {
    let Job::Failed { kind, .. } = &current.state else {
        return Err(Rejection::NotInTable);
    };
    if wanted.is_some_and(|wanted| wanted != *kind) {
        return Err(Rejection::WrongFailureKind);
    }
    Ok(fresh(current.input_revision))
}

fn requeue_stopped(current: &JobProgress) -> Result<JobProgress, Rejection> {
    match current.state {
        Job::Cancelled => Ok(fresh(current.input_revision)),
        Job::Failed { .. } => requeue_failed(current, None),
        Job::Queued | Job::Leased { .. } | Job::WaitingRetry { .. } | Job::Succeeded => {
            Err(Rejection::NotInTable)
        }
    }
}

fn holding_lease(current: &JobProgress, lease: LeaseToken) -> Result<(), Rejection> {
    match current.state {
        Job::Leased { lease: held, .. } if held == lease => Ok(()),
        Job::Leased { .. } | Job::Queued | Job::Cancelled => Err(Rejection::StaleLease),
        Job::WaitingRetry { .. } | Job::Succeeded | Job::Failed { .. } => {
            Err(Rejection::NotInTable)
        }
    }
}

/// Queued on `revision` with every counter back at zero, as after a manual retry in
/// meeting-capture.
fn fresh(revision: InputRevision) -> JobProgress {
    JobProgress::queued(revision)
}

fn with_state(current: &JobProgress, state: Job) -> JobProgress {
    JobProgress {
        state,
        ..current.clone()
    }
}

fn after(at: Timestamp, delay: std::time::Duration) -> Timestamp {
    let delay = SignedDuration::try_from(delay).unwrap_or(SignedDuration::MAX);
    at.saturating_add(delay).unwrap_or(Timestamp::MAX)
}
