//! `step`, the one way a `DesktopJob` changes state.
//!
//! | From | Event | To |
//! |---|---|---|
//! | Queued | Claimed | Running, next attempt |
//! | Running | `StepStarted` | Running at the step |
//! | Running | `RunSucceeded` | Done |
//! | Running | `RunFailedPassing` | `WaitingRetry`, or Failed `RetriesSpent` after 12 attempts |
//! | Running | `RunFailedOverBudget` | `WaitingRetry` until the budget opens, no attempt spent |
//! | Running | `RunFailedAwaitingOwner` | `AwaitingOwner`, no attempt spent |
//! | Running | `ArchiveHeldForLiveCall` | `WaitingRetry` for 5 min, no attempt spent |
//! | Running | `RunFailedServerDown` | `WaitingRetry` for 5 min, no attempt spent |
//! | Running | `RunFailedForGood` | Failed |
//! | Running | `HostRestarted` | Queued, or Failed `Local` after 3 lost runs |
//! | Running | `HostStopped` | Queued, nothing counted |
//! | `WaitingRetry`, `AwaitingOwner` | `RetryDue` | Running, next attempt |
//! | `WaitingRetry`, `AwaitingOwner`, Failed | `RequeueRequested` | Queued |
//! | Failed `ModelNotInstalled` | `ModelInstalled` | Queued |
//! | Done, diarise skipped for models | `SpeakerModelsInstalled` | Queued |
//! | Done, diarise skipped for models | `SpeakerMediaGone` | Done, diarise skipped for media |
//! | Queued, `WaitingRetry`, `AwaitingOwner` | `RowUnreadable` | Failed `Local` |
//!
//! Every other pair is an `InvalidJobStep`.

use jiff::{SignedDuration, Timestamp};

use crate::job::{DesktopJob, DesktopJobEvent, InvalidJobStep, JobFailure, JobStep, OwnerAction};
use crate::speaker_models::{SpeakerStep, SpeakerStepSkip};

/// The wait before the first retry. Each later retry doubles it, up to `MAX_RETRY_WAIT_S`.
const FIRST_RETRY_WAIT_S: i64 = 30;
const MAX_RETRY_WAIT_S: i64 = 600;
/// A job that failed this many runs in a row with a passing failure fails for good. With the
/// waits above that is 75 minutes of waiting.
const MAX_ATTEMPTS: u32 = 12;
/// A job whose run died with the host this many times fails, so one window that crashes the
/// native model cannot hold the queue's oldest place for good.
const MAX_INTERRUPTED_RUNS: u32 = 3;
/// How often a job waiting on the owner looks again, in case the owner fixed it outside the app.
const OWNER_RECHECK_S: i64 = 600;
/// How often an archive held for a live call looks again. The run that follows repeats no
/// finished step, so it costs a folder repair and a lock probe.
const LIVE_CALL_RECHECK_S: i64 = 300;
/// How often a job whose server was out of reach, or failed inside, asks again. The wait spends
/// no attempt and has no end: a server down for hours must not fail every call it ends on, and
/// each run repeats no finished step, so it costs a folder repair and one request.
const SERVER_DOWN_RECHECK_S: i64 = 300;

/// The job's next state. Pure: the caller stores the state it returns.
///
/// # Errors
///
/// Returns `InvalidJobStep` when `event` cannot happen in `current`.
pub(crate) fn step(
    current: &DesktopJob,
    event: DesktopJobEvent,
) -> Result<DesktopJob, InvalidJobStep> {
    let next = match current {
        DesktopJob::Queued {
            attempts_done,
            interrupted_runs,
        } => after_queued(*attempts_done, *interrupted_runs, event),
        DesktopJob::Running {
            attempt,
            interrupted_runs,
            ..
        } => after_running(*attempt, *interrupted_runs, event),
        DesktopJob::WaitingRetry {
            attempt,
            interrupted_runs,
            ..
        } => after_waiting(*attempt, *interrupted_runs, event),
        DesktopJob::AwaitingOwner {
            attempts_done,
            interrupted_runs,
            ..
        } => after_waiting(*attempts_done, *interrupted_runs, event),
        DesktopJob::Done { speakers } => after_done(*speakers, event),
        DesktopJob::Failed { failure } => after_failed(*failure, event),
    };
    next.ok_or_else(|| InvalidJobStep {
        from: current.clone(),
        event,
    })
}

fn after_queued(
    attempts_done: u32,
    interrupted_runs: u32,
    event: DesktopJobEvent,
) -> Option<DesktopJob> {
    match event {
        DesktopJobEvent::Claimed => Some(running(attempts_done, interrupted_runs)),
        DesktopJobEvent::RowUnreadable => Some(FAILED_LOCAL),
        DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::RequeueRequested
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::ModelInstalled
        | DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone => None,
    }
}

fn after_running(
    attempt: u32,
    interrupted_runs: u32,
    event: DesktopJobEvent,
) -> Option<DesktopJob> {
    // A run that spent no attempt: the next run takes its number again.
    let attempts_done = attempt.saturating_sub(1);
    match event {
        DesktopJobEvent::HostRestarted => {
            let interrupted_runs = interrupted_runs.saturating_add(1);
            if interrupted_runs >= MAX_INTERRUPTED_RUNS {
                Some(FAILED_LOCAL)
            } else {
                Some(DesktopJob::Queued {
                    attempts_done,
                    interrupted_runs,
                })
            }
        }
        DesktopJobEvent::HostStopped => Some(DesktopJob::Queued {
            attempts_done,
            interrupted_runs,
        }),
        DesktopJobEvent::StepStarted { step } => Some(DesktopJob::Running {
            attempt,
            interrupted_runs,
            step,
        }),
        DesktopJobEvent::RunSucceeded { speakers } => Some(DesktopJob::Done { speakers }),
        DesktopJobEvent::RunFailedPassing { at } => {
            Some(after_passing_failure(attempt, interrupted_runs, at))
        }
        DesktopJobEvent::RunFailedOverBudget { at, retry_after_s } => {
            Some(DesktopJob::WaitingRetry {
                attempt: attempts_done,
                interrupted_runs,
                due_at: later(at, i64::try_from(retry_after_s).unwrap_or(MAX_RETRY_WAIT_S)),
            })
        }
        DesktopJobEvent::RunFailedAwaitingOwner { at, action } => {
            Some(awaiting_owner(action, attempts_done, interrupted_runs, at))
        }
        DesktopJobEvent::ArchiveHeldForLiveCall { at } => Some(DesktopJob::WaitingRetry {
            attempt: attempts_done,
            interrupted_runs,
            due_at: later(at, LIVE_CALL_RECHECK_S),
        }),
        DesktopJobEvent::RunFailedServerDown { at } => Some(DesktopJob::WaitingRetry {
            attempt: attempts_done,
            interrupted_runs,
            due_at: later(at, SERVER_DOWN_RECHECK_S),
        }),
        DesktopJobEvent::RunFailedForGood { failure } => Some(DesktopJob::Failed { failure }),
        DesktopJobEvent::Claimed
        | DesktopJobEvent::RequeueRequested
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::ModelInstalled
        | DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone
        | DesktopJobEvent::RowUnreadable => None,
    }
}

/// The wait after a passing failure in run `attempt`: 30 s, doubling to 600 s, and `Failed` after
/// `MAX_ATTEMPTS` runs.
fn after_passing_failure(attempt: u32, interrupted_runs: u32, at: Timestamp) -> DesktopJob {
    if attempt >= MAX_ATTEMPTS {
        return DesktopJob::Failed {
            failure: JobFailure::RetriesSpent,
        };
    }
    let doublings = attempt.saturating_sub(1).min(16);
    let wait_s = FIRST_RETRY_WAIT_S
        .saturating_mul(1_i64 << doublings)
        .min(MAX_RETRY_WAIT_S);
    DesktopJob::WaitingRetry {
        attempt,
        interrupted_runs,
        due_at: later(at, wait_s),
    }
}

fn awaiting_owner(
    action: OwnerAction,
    attempts_done: u32,
    interrupted_runs: u32,
    at: Timestamp,
) -> DesktopJob {
    DesktopJob::AwaitingOwner {
        action,
        attempts_done,
        interrupted_runs,
        due_at: later(at, OWNER_RECHECK_S),
    }
}

/// `WaitingRetry` and `AwaitingOwner` after `attempts_done` attempts.
fn after_waiting(
    attempts_done: u32,
    interrupted_runs: u32,
    event: DesktopJobEvent,
) -> Option<DesktopJob> {
    match event {
        DesktopJobEvent::RetryDue => Some(running(attempts_done, interrupted_runs)),
        DesktopJobEvent::RequeueRequested => Some(DesktopJob::Queued {
            attempts_done,
            interrupted_runs,
        }),
        DesktopJobEvent::RowUnreadable => Some(FAILED_LOCAL),
        DesktopJobEvent::Claimed
        | DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::ModelInstalled
        | DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone => None,
    }
}

const QUEUED_AGAIN: DesktopJob = DesktopJob::Queued {
    attempts_done: 0,
    interrupted_runs: 0,
};

const FAILED_LOCAL: DesktopJob = DesktopJob::Failed {
    failure: JobFailure::Local,
};

const fn running(attempts_done: u32, interrupted_runs: u32) -> DesktopJob {
    DesktopJob::Running {
        attempt: attempts_done.saturating_add(1),
        interrupted_runs,
        step: JobStep::Repair,
    }
}

fn later(at: Timestamp, wait_s: i64) -> Timestamp {
    match at.checked_add(SignedDuration::from_secs(wait_s)) {
        Ok(due_at) => due_at,
        Err(_) => at,
    }
}

fn after_done(speakers: SpeakerStep, event: DesktopJobEvent) -> Option<DesktopJob> {
    let skipped_for_models = match speakers {
        SpeakerStep::Skipped {
            reason: SpeakerStepSkip::ModelsNotInstalled,
        } => true,
        SpeakerStep::Diarized
        | SpeakerStep::Skipped {
            reason: SpeakerStepSkip::MediaGone,
        } => false,
    };
    match event {
        // Every other step left its record, so the run that follows only diarises.
        DesktopJobEvent::SpeakerModelsInstalled if skipped_for_models => Some(QUEUED_AGAIN),
        DesktopJobEvent::SpeakerMediaGone if skipped_for_models => Some(DesktopJob::Done {
            speakers: SpeakerStep::Skipped {
                reason: SpeakerStepSkip::MediaGone,
            },
        }),
        DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone
        | DesktopJobEvent::Claimed
        | DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::RequeueRequested
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::ModelInstalled
        | DesktopJobEvent::RowUnreadable => None,
    }
}

fn after_failed(failure: JobFailure, event: DesktopJobEvent) -> Option<DesktopJob> {
    match event {
        DesktopJobEvent::RequeueRequested => Some(QUEUED_AGAIN),
        DesktopJobEvent::ModelInstalled => match failure {
            JobFailure::ModelNotInstalled => Some(QUEUED_AGAIN),
            JobFailure::Refused
            | JobFailure::Local
            | JobFailure::RetriesSpent
            | JobFailure::DriveNeedsConsent => None,
        },
        DesktopJobEvent::Claimed
        | DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone
        | DesktopJobEvent::RowUnreadable => None,
    }
}
