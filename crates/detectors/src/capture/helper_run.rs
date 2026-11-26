//! Whether the video helper process runs, from supervisor failures and helper recordings. Audio
//! reports its outage itself, so it has no use for this proving.

use jiff::{SignedDuration, Timestamp};

use crate::context::CallContext;
use crate::signal::Restarts;

/// A video helper the supervisor gave up on stays down until it records this long with no failure.
/// A helper that records for a few seconds and crashes would otherwise clear the problem at
/// each start and never last the 30 s a notice needs.
const STEADY_RECORDING: SignedDuration = SignedDuration::from_mins(1);

/// The video helper process.
///
/// | From | Event | To |
/// |---|---|---|
/// | any | `Failed(r)`, supervisor `r` | `Down(r)` |
/// | `Down(Retrying)` | `Recorded` | `Running` |
/// | `Down(Exhausted)` | `Recorded` at `t` | `Proving { since: t }` |
/// | `Running`, `Proving` | `Recorded` | unchanged |
///
/// `Proving` counts as down until the recording has lasted `STEADY_RECORDING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperRun {
    Running,
    /// A failure came after the last recording.
    Down(Restarts),
    /// It records again after the supervisor gave up on it.
    Proving {
        since: Timestamp,
    },
}

/// What moves a [`HelperRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunEvent {
    Failed(Restarts),
    Recorded { at: Timestamp },
}

impl HelperRun {
    /// The run after `event`. Pure.
    pub(crate) fn step(self, event: RunEvent) -> Self {
        match (self, event) {
            (Self::Running | Self::Down(_) | Self::Proving { .. }, RunEvent::Failed(restarts)) => {
                Self::Down(restarts)
            }
            (Self::Down(Restarts::Retrying), RunEvent::Recorded { .. }) => Self::Running,
            (Self::Down(Restarts::Exhausted), RunEvent::Recorded { at }) => {
                Self::Proving { since: at }
            }
            (Self::Running | Self::Proving { .. }, RunEvent::Recorded { .. }) => self,
        }
    }

    pub(crate) fn is_down(self, now: Timestamp, context: &CallContext<'_>) -> bool {
        match self {
            Self::Running => false,
            Self::Down(_) => true,
            Self::Proving { .. } => self
                .steady_deadline(context)
                .is_some_and(|deadline| now < deadline),
        }
    }

    /// When a proving helper's recording has lasted long enough to count.
    pub(crate) fn steady_deadline(self, context: &CallContext<'_>) -> Option<Timestamp> {
        match self {
            Self::Proving { since } => Some(context.deadline(since, STEADY_RECORDING)),
            Self::Running | Self::Down(_) => None,
        }
    }
}
