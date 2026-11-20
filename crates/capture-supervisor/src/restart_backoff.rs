//! When a failed capture helper restarts, and when the capture gives up. Std only, and the
//! caller passes the time, so the policy runs the same on any clock. Hand-written: `backon` and
//! `backoff` run the retries themselves and grow delays by a factor. This table is fixed, resets
//! after a steady run, and the call thread must keep handling reports between tries.

use std::time::{Duration, Instant};

/// The wait before each of the first restarts, as meeting-capture had them.
const FIRST_DELAYS: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(30),
];
/// The wait before each later restart. A fault that outlasts a few seconds, such as a device
/// the OS holds, often clears within minutes.
const LATE_DELAY: Duration = Duration::from_secs(300);
/// Restarts at `LATE_DELAY` before the capture gives up: about an hour of failures.
const LATE_RESTARTS: usize = 12;
/// A helper that recorded this long before it failed works: its failure starts a new count.
const STEADY_RUN: Duration = Duration::from_secs(60);

/// What the current helper has delivered.
#[derive(Debug, Default, Clone, Copy)]
enum HelperRun {
    #[default]
    NoSamples,
    RecordingSince(Instant),
}

/// The failures of one helper role of a call. They count in a row, with no time window: a helper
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
        let delay = match FIRST_DELAYS.get(self.failure_count - 1) {
            Some(delay) => *delay,
            None if self.failure_count <= FIRST_DELAYS.len() + LATE_RESTARTS => LATE_DELAY,
            None => return Restart::GiveUp,
        };
        Restart::After {
            delay,
            attempt: u8::try_from(self.failure_count).unwrap_or(u8::MAX),
        }
    }

    /// The helper delivered its first sample, or its first frame, after a start command.
    pub(crate) fn note_recording(&mut self, now: Instant) {
        self.helper_run = HelperRun::RecordingSince(now);
    }
}
