//! When a failed capture helper restarts, and when the capture gives up. Std only, and the
//! caller passes the time, so the policy runs the same on any clock.

use std::time::{Duration, Instant};

/// The wait before each restart.
const RESTART_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// A helper that recorded this long before it failed works: its failure starts a new count.
const STEADY_RUN: Duration = Duration::from_secs(60);

/// What the current helper has delivered.
#[derive(Debug, Default, Clone, Copy)]
enum HelperRun {
    #[default]
    NoSamples,
    RecordingSince(Instant),
}

/// The failures of the helper of one call. They count in a row, with no time window: a helper
/// that fails every 30 s must still reach the end of the restarts.
#[derive(Debug, Default)]
pub(crate) struct RestartBackoff {
    failure_count: usize,
    helper_run: HelperRun,
}

/// What to do after one failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restart {
    /// Start a new helper after `delay`. `attempt` counts from 1.
    After { delay: Duration, attempt: u8 },
    /// Every delay was used and no helper recorded for `STEADY_RUN`.
    GiveUp,
}

impl RestartBackoff {
    pub(crate) fn note_failure(&mut self, now: Instant) -> Restart {
        match std::mem::take(&mut self.helper_run) {
            HelperRun::RecordingSince(since) if now.duration_since(since) >= STEADY_RUN => {
                self.failure_count = 0;
            }
            // A first buffer alone does not show that the helper works.
            HelperRun::RecordingSince(_) | HelperRun::NoSamples => {}
        }
        self.failure_count = self.failure_count.saturating_add(1);
        match RESTART_DELAYS.get(self.failure_count - 1) {
            Some(delay) => Restart::After {
                delay: *delay,
                attempt: u8::try_from(self.failure_count).unwrap_or(u8::MAX),
            },
            None => Restart::GiveUp,
        }
    }

    /// The helper delivered its first sample after a start command.
    pub(crate) fn note_recording(&mut self, now: Instant) {
        self.helper_run = HelperRun::RecordingSince(now);
    }
}
