//! The lifecycle of one desktop job. `lifefs_core::job` models leases, input revisions and
//! pipeline deploys of a multi-worker server queue; one host process on one SQLite file has none
//! of those, so the desktop job is this smaller enum.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// The wait before the first retry. Each later retry doubles it, up to `MAX_RETRY_WAIT_S`.
const FIRST_RETRY_WAIT_S: i64 = 30;
const MAX_RETRY_WAIT_S: i64 = 600;
/// A job that failed this many runs in a row with a passing failure fails for good. With the
/// waits above that is 75 minutes of waiting.
const MAX_ATTEMPTS: u32 = 12;
/// A job whose run died with the host this many times fails, so one window that crashes the
/// native model cannot hold the queue's oldest place for good.
const MAX_INTERRUPTED_RUNS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DesktopJob {
    /// Due now. `interrupted_runs` counts the runs of this job that died with their host; a row
    /// written before the count existed reads as 0.
    Queued {
        #[serde(default)]
        interrupted_runs: u32,
    },
    /// The host runs it. A host that died left it here; the next host queues it again, or fails
    /// it on the third time.
    Running {
        attempt: u32,
        #[serde(default)]
        interrupted_runs: u32,
    },
    /// A failure that may pass, such as no network. Due again at `due_at`.
    WaitingRetry {
        attempt: u32,
        #[serde(default)]
        interrupted_runs: u32,
        due_at: Timestamp,
    },
    /// Every line is in the outbox.
    Done,
    /// A failure that a retry repeats.
    Failed { failure: JobFailure },
}

/// Why a job failed for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobFailure {
    /// The provider refused the token, the account or the request.
    Refused,
    /// The call folder, its stems or a reply could not be read, or the run died with its host
    /// three times.
    Local,
    /// The speech model is not installed. The job is queued again once it is.
    ModelNotInstalled,
    /// Every one of `MAX_ATTEMPTS` runs met a failure that may pass, such as a server that is
    /// down.
    RetriesSpent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopJobEvent {
    /// The host took the job.
    Claimed,
    /// A host started and found the job running under a host that is gone.
    HostRestarted,
    RunSucceeded,
    /// The run failed in a way that may pass.
    RunFailedPassing {
        at: Timestamp,
    },
    /// The server holds no Deepgram key yet. The job waits and spends no attempt.
    RunFailedAwaitingServerKey {
        at: Timestamp,
    },
    RunFailedForGood {
        failure: JobFailure,
    },
    /// The user asked for a failed job to run again.
    RequeueRequested,
    /// The retry wait is over.
    RetryDue,
    /// The speech model is now complete on disk.
    ModelInstalled,
    /// The job's row holds a call key that is not a call key, so no run can start.
    RowUnreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a desktop job in {from:?} cannot take {event:?}")]
pub struct InvalidJobStep {
    pub from: DesktopJob,
    pub event: DesktopJobEvent,
}

/// The job's next state. Pure: the caller stores the state it returns.
///
/// # Errors
///
/// Returns `InvalidJobStep` when `event` cannot happen in `current`.
pub fn step(current: &DesktopJob, event: DesktopJobEvent) -> Result<DesktopJob, InvalidJobStep> {
    let invalid = || InvalidJobStep {
        from: current.clone(),
        event,
    };
    match (current, event) {
        (DesktopJob::Queued { interrupted_runs }, DesktopJobEvent::Claimed) => {
            Ok(DesktopJob::Running {
                attempt: 1,
                interrupted_runs: *interrupted_runs,
            })
        }
        (
            DesktopJob::WaitingRetry {
                attempt,
                interrupted_runs,
                ..
            },
            DesktopJobEvent::RetryDue,
        ) => Ok(DesktopJob::Running {
            attempt: attempt.saturating_add(1),
            interrupted_runs: *interrupted_runs,
        }),
        (
            DesktopJob::Running {
                interrupted_runs, ..
            },
            DesktopJobEvent::HostRestarted,
        ) => {
            let interrupted_runs = interrupted_runs.saturating_add(1);
            if interrupted_runs >= MAX_INTERRUPTED_RUNS {
                Ok(DesktopJob::Failed {
                    failure: JobFailure::Local,
                })
            } else {
                Ok(DesktopJob::Queued { interrupted_runs })
            }
        }
        (DesktopJob::Running { .. }, DesktopJobEvent::RunSucceeded) => Ok(DesktopJob::Done),
        (DesktopJob::Running { attempt, .. }, DesktopJobEvent::RunFailedPassing { .. })
            if *attempt >= MAX_ATTEMPTS =>
        {
            Ok(DesktopJob::Failed {
                failure: JobFailure::RetriesSpent,
            })
        }
        (
            DesktopJob::Running {
                interrupted_runs, ..
            },
            DesktopJobEvent::RunFailedAwaitingServerKey { at },
        ) => Ok(DesktopJob::WaitingRetry {
            // The wait for the owner has no limit, so it counts no attempt.
            attempt: 0,
            interrupted_runs: *interrupted_runs,
            due_at: at
                .checked_add(jiff::SignedDuration::from_secs(MAX_RETRY_WAIT_S))
                .unwrap_or(at),
        }),
        (DesktopJob::Failed { .. }, DesktopJobEvent::RequeueRequested) => Ok(DesktopJob::Queued {
            interrupted_runs: 0,
        }),
        (
            DesktopJob::Running {
                attempt,
                interrupted_runs,
            },
            DesktopJobEvent::RunFailedPassing { at },
        ) => {
            let doublings = attempt.saturating_sub(1).min(16);
            let wait_s = FIRST_RETRY_WAIT_S
                .saturating_mul(1_i64 << doublings)
                .min(MAX_RETRY_WAIT_S);
            let due_at = at
                .checked_add(jiff::SignedDuration::from_secs(wait_s))
                .unwrap_or(at);
            Ok(DesktopJob::WaitingRetry {
                attempt: *attempt,
                interrupted_runs: *interrupted_runs,
                due_at,
            })
        }
        (DesktopJob::Running { .. }, DesktopJobEvent::RunFailedForGood { failure }) => {
            Ok(DesktopJob::Failed { failure })
        }
        (
            DesktopJob::Failed {
                failure: JobFailure::ModelNotInstalled,
            },
            DesktopJobEvent::ModelInstalled,
        ) => Ok(DesktopJob::Queued {
            interrupted_runs: 0,
        }),
        (
            DesktopJob::Queued { .. } | DesktopJob::WaitingRetry { .. },
            DesktopJobEvent::RowUnreadable,
        ) => Ok(DesktopJob::Failed {
            failure: JobFailure::Local,
        }),
        (
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::Done
            | DesktopJob::Failed { .. },
            DesktopJobEvent::Claimed
            | DesktopJobEvent::HostRestarted
            | DesktopJobEvent::RunSucceeded
            | DesktopJobEvent::RunFailedPassing { .. }
            | DesktopJobEvent::RunFailedAwaitingServerKey { .. }
            | DesktopJobEvent::RunFailedForGood { .. }
            | DesktopJobEvent::RequeueRequested
            | DesktopJobEvent::RetryDue
            | DesktopJobEvent::ModelInstalled
            | DesktopJobEvent::RowUnreadable,
        ) => Err(invalid()),
    }
}
