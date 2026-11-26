//! When a failed capture helper restarts. Std only, and the caller passes the time, so the policy
//! runs the same on any clock. Hand-written: `backon` and `backoff` run the retries themselves and
//! grow delays by a factor. These tables are fixed, the count resets after a steady run, and the
//! call thread must keep handling reports between tries.

use std::time::{Duration, Instant};

/// The wait before each of the first restarts, as meeting-capture had them.
const QUICK_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// The audio wait after the quick restarts, with no end while the call is live, as
/// meeting-capture had it (`restart_backoff.rs:17` at `9ea7e3a`). A device change ends it early.
/// Public so the tray states the interval from the one value.
pub const AUDIO_LATE_DELAY: Duration = Duration::from_secs(30);
/// The video waits after the quick restarts. Video gives up within its audio segment.
const VIDEO_LATE_DELAYS: [Duration; 13] = [
    Duration::from_secs(30),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
    Duration::from_secs(300),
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

/// The failures of one helper role of a call. They count in a row, with no time window: a helper
/// that fails every 30 s must still leave the quick restarts.
#[derive(Debug, Default)]
pub(crate) struct RestartBackoff {
    failure_count: usize,
    helper_run: HelperRun,
}

/// Which part of the restart table a failure reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartPace {
    /// One of the first restarts, seconds apart. The owner is not told yet.
    Quick,
    /// The quick restarts did not bring the helper back.
    Late,
}

/// When the audio helper starts again after one failure. Audio never gives up while the call
/// is live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioRestart {
    pub(crate) delay: Duration,
    /// Counts from 1, and stays at `u8::MAX` past it.
    pub(crate) attempt: u8,
    pub(crate) pace: RestartPace,
}

/// What to do after one video failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoRestart {
    /// Start a new helper after `delay`. `attempt` counts from 1.
    After { delay: Duration, attempt: u8 },
    /// Every delay was used and no helper recorded for `STEADY_RUN`.
    GiveUp,
}

impl RestartBackoff {
    pub(crate) fn note_audio_failure(&mut self, now: Instant) -> AudioRestart {
        let failure_count = self.note_failure(now);
        let (delay, pace) = match QUICK_DELAYS.get(failure_count - 1) {
            Some(delay) => (*delay, RestartPace::Quick),
            None => (AUDIO_LATE_DELAY, RestartPace::Late),
        };
        AudioRestart {
            delay,
            attempt: attempt_number(failure_count),
            pace,
        }
    }

    pub(crate) fn note_video_failure(&mut self, now: Instant) -> VideoRestart {
        let failure_count = self.note_failure(now);
        let delay = QUICK_DELAYS
            .iter()
            .chain(VIDEO_LATE_DELAYS.iter())
            .nth(failure_count - 1);
        match delay {
            Some(delay) => VideoRestart::After {
                delay: *delay,
                attempt: attempt_number(failure_count),
            },
            None => VideoRestart::GiveUp,
        }
    }

    /// The failure count with this failure, from 1.
    fn note_failure(&mut self, now: Instant) -> usize {
        match std::mem::take(&mut self.helper_run) {
            HelperRun::RecordingSince(since) if now.duration_since(since) >= STEADY_RUN => {
                self.failure_count = 0;
            }
            // A first buffer alone does not show that the helper works.
            HelperRun::RecordingSince(_) | HelperRun::NoSamples => {}
        }
        self.failure_count = self.failure_count.saturating_add(1);
        self.failure_count
    }

    /// Whether the current helper has recorded for `STEADY_RUN`, so its next failure starts a
    /// new count.
    pub(crate) fn is_run_steady(&self, now: Instant) -> bool {
        match self.helper_run {
            HelperRun::RecordingSince(since) => now.duration_since(since) >= STEADY_RUN,
            HelperRun::NoSamples => false,
        }
    }

    /// The helper delivered its first sample, or its first frame, after a start command.
    pub(crate) fn note_recording(&mut self, now: Instant) {
        self.helper_run = HelperRun::RecordingSince(now);
    }
}

fn attempt_number(failure_count: usize) -> u8 {
    u8::try_from(failure_count).unwrap_or(u8::MAX)
}
