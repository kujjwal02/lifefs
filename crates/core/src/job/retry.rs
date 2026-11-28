//! Lease timing and retry delays as data. Values from meeting-capture `lease.rs` and
//! `retry_schedule.rs` (decision 25).

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{FailureKind, NetworkFault, Recurrence, RunProgress, StepFailure, WaitKind};

/// A lease not renewed for this long belongs to a worker that died mid-run.
pub const LEASE_DURATION: Duration = Duration::from_mins(2);
/// How often a running worker renews its lease, well within [`LEASE_DURATION`].
pub const LEASE_RENEW_INTERVAL: Duration = Duration::from_secs(30);
/// Renewal stops this long after the lease was taken. Longer than any step should take, a
/// claude-code extraction included.
pub const MAX_RUN_TIME: Duration = Duration::from_mins(15);
/// meeting-capture retried "at the next sweep", and swept every 5 minutes. A wait that the old
/// code left to the sweep waits this long, so an offline Mac does not spin.
pub const SWEEP_INTERVAL: Duration = Duration::from_mins(5);

const RESOURCE_HELD_TRIES: usize = 12;
/// A day of sweeps past the network list. A link that keeps moving resets the count, so only a
/// job that made no progress for a day fails.
const NETWORK_MAX_TRIES: u32 = 3 + 288;
/// Twelve full runs of saved progress with no finish points at a step that never ends.
const OUT_OF_RUN_TIME_MAX_TRIES: u32 = 12;
/// Leases that ran out without a result. A worker killed this often by one job is a bug; a Mac
/// that slept mid-run accounts for the first few.
pub const MAX_LEASE_EXPIRIES: u32 = 5;

/// The delay before each try, then what happens past the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetrySchedule {
    /// The wait before try 1, 2, ... after a failure.
    pub delays: &'static [Duration],
    pub past_schedule: PastSchedule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PastSchedule {
    GiveUp(FailureKind),
    /// Retry every `every` until `max_tries` failed tries, then fail as `give_up_as`.
    RetryEvery {
        every: Duration,
        max_tries: u32,
        give_up_as: FailureKind,
    },
    /// As `RetryEvery`, but a service fault that repeats the last failure doubles the last
    /// delay for each try past the list, up to `max_delay`: the service is broken on its side.
    BackOffOnRepeat {
        every: Duration,
        max_delay: Duration,
        max_tries: u32,
        give_up_as: FailureKind,
    },
}

/// 5 min, 30 min, 2 h, then give up. Spaced to outlast a rate-limit window or a laptop that went
/// offline. meeting-capture's extraction schedule.
pub const TRANSIENT_SCHEDULE: RetrySchedule = RetrySchedule {
    delays: &[
        Duration::from_mins(5),
        Duration::from_mins(30),
        Duration::from_hours(2),
    ],
    past_schedule: PastSchedule::GiveUp(FailureKind::Transient),
};

/// 5 min, 30 min, 2 h, then every sweep for a day; a repeating service fault doubles up to 24 h.
/// Each try resumes where the last one stopped.
pub const NETWORK_SCHEDULE: RetrySchedule = RetrySchedule {
    delays: &[
        Duration::from_mins(5),
        Duration::from_mins(30),
        Duration::from_hours(2),
    ],
    past_schedule: PastSchedule::BackOffOnRepeat {
        every: SWEEP_INTERVAL,
        max_delay: Duration::from_hours(24),
        max_tries: NETWORK_MAX_TRIES,
        give_up_as: FailureKind::Transient,
    },
};

/// 12 tries a sweep apart, about an hour. A lock held that long belongs to a stuck process,
/// which a person must look at.
pub const RESOURCE_HELD_SCHEDULE: RetrySchedule = RetrySchedule {
    delays: &[SWEEP_INTERVAL; RESOURCE_HELD_TRIES],
    past_schedule: PastSchedule::GiveUp(FailureKind::NeedsUser),
};

/// Nothing failed, so the step resumes at once, up to 12 times.
pub const OUT_OF_RUN_TIME_SCHEDULE: RetrySchedule = RetrySchedule {
    delays: &[],
    past_schedule: PastSchedule::RetryEvery {
        every: Duration::ZERO,
        max_tries: OUT_OF_RUN_TIME_MAX_TRIES,
        give_up_as: FailureKind::Transient,
    },
};

impl WaitKind {
    #[must_use]
    pub const fn schedule(self) -> RetrySchedule {
        match self {
            WaitKind::Transient => TRANSIENT_SCHEDULE,
            WaitKind::Network => NETWORK_SCHEDULE,
            WaitKind::ResourceHeld => RESOURCE_HELD_SCHEDULE,
            WaitKind::OutOfRunTime => OUT_OF_RUN_TIME_SCHEDULE,
        }
    }
}

/// Failed tries so far, one counter per wait kind. Stored as columns on the job row, not in the
/// state, so a lease between two failures keeps the count (decision 19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct RetryCounts {
    pub transient: u32,
    pub network: u32,
    pub resource_held: u32,
    pub out_of_run_time: u32,
    /// Leases that ran out without a result. Not a wait kind: no failure was reported.
    pub lease_expiries: u32,
}

impl RetryCounts {
    pub const NONE: Self = Self {
        transient: 0,
        network: 0,
        resource_held: 0,
        out_of_run_time: 0,
        lease_expiries: 0,
    };

    #[must_use]
    pub const fn get(self, wait: WaitKind) -> u32 {
        match wait {
            WaitKind::Transient => self.transient,
            WaitKind::Network => self.network,
            WaitKind::ResourceHeld => self.resource_held,
            WaitKind::OutOfRunTime => self.out_of_run_time,
        }
    }

    #[must_use]
    pub const fn with(self, wait: WaitKind, count: u32) -> Self {
        let mut counts = self;
        match wait {
            WaitKind::Transient => counts.transient = count,
            WaitKind::Network => counts.network = count,
            WaitKind::ResourceHeld => counts.resource_held = count,
            WaitKind::OutOfRunTime => counts.out_of_run_time = count,
        }
        counts
    }
}

/// What follows a failed try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryDecision {
    Wait {
        wait: WaitKind,
        delay: Duration,
        counts: RetryCounts,
    },
    Fail(FailureKind),
}

/// The next move after `failure`, given the row's counters before it.
#[must_use]
pub(crate) fn next_retry(failure: StepFailure, counts: RetryCounts) -> RetryDecision {
    let (wait, is_repeated_service_fault, has_saved_work) = match failure {
        StepFailure::NeedsUser => return RetryDecision::Fail(FailureKind::NeedsUser),
        StepFailure::NeedsCodeFix => return RetryDecision::Fail(FailureKind::NeedsCodeFix),
        StepFailure::Transient => (WaitKind::Transient, false, false),
        StepFailure::ResourceHeld => (WaitKind::ResourceHeld, false, false),
        StepFailure::OutOfRunTime => (WaitKind::OutOfRunTime, false, false),
        StepFailure::Network {
            fault,
            progress,
            recurrence,
        } => (
            WaitKind::Network,
            fault == NetworkFault::Service && recurrence == Recurrence::SameAsLast,
            progress == RunProgress::SavedWork,
        ),
    };
    // A try that saved work restarts the count, so a slow link that keeps moving keeps the
    // short delay.
    let attempt = if has_saved_work {
        1
    } else {
        counts.get(wait).saturating_add(1)
    };
    let counts = counts.with(wait, attempt);
    match wait
        .schedule()
        .delay_before(attempt, is_repeated_service_fault)
    {
        Ok(delay) => RetryDecision::Wait {
            wait,
            delay,
            counts,
        },
        Err(kind) => RetryDecision::Fail(kind),
    }
}

impl RetrySchedule {
    /// The delay before try `attempt`, counted from 1, or the failure kind to give up as.
    /// `is_repeated_fault` is a service fault the same as the last one, which `BackOffOnRepeat`
    /// doubles. The one reader of a schedule: every retry loop asks it.
    ///
    /// # Errors
    /// The schedule's give-up kind once `attempt` is past its tries.
    pub fn delay_before(
        self,
        attempt: u32,
        is_repeated_fault: bool,
    ) -> Result<Duration, FailureKind> {
        let index = usize::try_from(attempt.saturating_sub(1)).unwrap_or(usize::MAX);
        match self.delays.get(index) {
            Some(delay) => Ok(*delay),
            None => past_schedule_delay(self, attempt, is_repeated_fault),
        }
    }
}

/// The delay before `attempt`, past the schedule's list, or the failure kind to give up as.
fn past_schedule_delay(
    schedule: RetrySchedule,
    attempt: u32,
    is_repeated_service_fault: bool,
) -> Result<Duration, FailureKind> {
    Ok(match schedule.past_schedule {
        PastSchedule::GiveUp(kind) => return Err(kind),
        PastSchedule::RetryEvery {
            max_tries,
            give_up_as,
            ..
        }
        | PastSchedule::BackOffOnRepeat {
            max_tries,
            give_up_as,
            ..
        } if attempt > max_tries => return Err(give_up_as),
        PastSchedule::RetryEvery { every, .. } => every,
        PastSchedule::BackOffOnRepeat { every, .. } if !is_repeated_service_fault => every,
        PastSchedule::BackOffOnRepeat {
            every, max_delay, ..
        } => {
            let listed = u32::try_from(schedule.delays.len()).unwrap_or(u32::MAX);
            let doublings = attempt.saturating_sub(listed).min(16);
            let last = schedule.delays.last().copied().unwrap_or(every);
            last.saturating_mul(2_u32.saturating_pow(doublings))
                .min(max_delay)
        }
    })
}
