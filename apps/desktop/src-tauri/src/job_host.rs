//! The job host process as the app's keeper sees it: one enum with a pure `step`. A host that
//! exits soon after its start waits longer before the next spawn, up to a minute.

use std::time::{Duration, Instant};

/// A host that ran this long was healthy, so its next restart is quick again.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
const LONGEST_WAIT_SECS: u64 = 60;

/// The job host process as the app sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobHost {
    /// Due to be spawned now.
    Due {
        failed_starts: u8,
    },
    Running {
        failed_starts: u8,
        since: Instant,
    },
    /// Exited or failed to spawn; spawned again at `until`.
    Waiting {
        failed_starts: u8,
        until: Instant,
    },
    /// The app is quitting. Nothing is spawned again.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobHostEvent {
    Spawned { at: Instant },
    SpawnFailed { at: Instant },
    Exited { at: Instant },
    WaitEnded,
    AppQuit,
}

impl JobHost {
    /// The next state. An event that does not apply keeps the state.
    #[must_use]
    pub fn step(self, event: JobHostEvent) -> Self {
        match (self, event) {
            (_, JobHostEvent::AppQuit) => Self::Closed,
            (Self::Due { failed_starts }, JobHostEvent::Spawned { at }) => Self::Running {
                failed_starts,
                since: at,
            },
            (Self::Due { failed_starts }, JobHostEvent::SpawnFailed { at }) => {
                waiting(failed_starts, at)
            }
            (
                Self::Running {
                    failed_starts,
                    since,
                },
                JobHostEvent::Exited { at },
            ) => {
                let was_healthy = at.duration_since(since) >= HEALTHY_AFTER;
                waiting(if was_healthy { 0 } else { failed_starts }, at)
            }
            (Self::Waiting { failed_starts, .. }, JobHostEvent::WaitEnded) => {
                Self::Due { failed_starts }
            }
            (
                state @ (Self::Due { .. }
                | Self::Running { .. }
                | Self::Waiting { .. }
                | Self::Closed),
                JobHostEvent::Spawned { .. }
                | JobHostEvent::SpawnFailed { .. }
                | JobHostEvent::Exited { .. }
                | JobHostEvent::WaitEnded,
            ) => state,
        }
    }
}

/// 1, 2, 4 s and on, to a minute.
fn waiting(failed_starts: u8, at: Instant) -> JobHost {
    let wait_secs = 1_u64
        .checked_shl(u32::from(failed_starts))
        .map_or(LONGEST_WAIT_SECS, |secs| secs.min(LONGEST_WAIT_SECS));
    JobHost::Waiting {
        failed_starts: failed_starts.saturating_add(1),
        until: at + Duration::from_secs(wait_secs),
    }
}

/// The state's name, for the `lifecycle.from` and `lifecycle.to` log fields.
pub const fn name(state: JobHost) -> &'static str {
    match state {
        JobHost::Due { .. } => "due",
        JobHost::Running { .. } => "running",
        JobHost::Waiting { .. } => "waiting",
        JobHost::Closed => "closed",
    }
}
