//! The time limits the call lifecycle applies, and the floor under the idle limit (decision 59).

use jiff::SignedDuration;
use serde::{Deserialize, Serialize};

/// The two time limits `step` applies, passed in as input so the lifecycle stays pure. The server
/// reads the idle limit from its config; the rejoin window follows from it.
///
/// A call whose newest line, by its own time and by the time the server received it, is
/// [`idle_timeout`](Self::idle_timeout) old ends with [`CallEndReason::Idle`] at that line: the
/// browser quit or crashed without a `call_ended`. A live Meet tab sends a heartbeat every
/// minute, so a silent meeting stays open. The server must also have been able to store the
/// call's lines for this long: quiet time starts when its [`LineIntake`] opened. A tab the user
/// stopped keeps its heartbeat, so a Stop of any length keeps the call open, and a browser that
/// dies in a Stop ends it idle.
///
/// A call that ended [`rejoin_window`](Self::rejoin_window) ago or less, with an end that was a
/// [`EndKind::Drop`], opens again on a rejoin or a late line and keeps its id. The window is
/// twice the idle limit and counts from the end's time. An idle end lands at the call's last
/// line, so the window runs from that line, not from the sweep: a sweep held back by a closed
/// intake, or a Mac asleep for more than the window, leaves no rejoin.
///
/// [`CallEndReason::Idle`]: super::CallEndReason::Idle
/// [`LineIntake`]: super::LineIntake
/// [`EndKind::Drop`]: super::EndKind::Drop
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallLimits {
    idle_timeout: SignedDuration,
}

/// Whether the idle limit must be at least [`CallLimits::MIN_IDLE_TIMEOUT_MS`] (decision 59). The
/// server config names it `calls.idle_floor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdleFloor {
    /// Three heartbeats, so a live call never ends idle between two of them.
    #[default]
    Heartbeats,
    /// The dev drill and `tools/live` run limits of seconds. A live call can end idle under them,
    /// which a drill wants.
    DrillOverride,
}

/// An idle limit under the floor. Names the value found and the floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "idle_timeout_ms is {found_ms}; it must be at least {floor_ms} (3 heartbeats), or the floor \
     must be the drill override"
)]
pub struct IdleTimeoutBelowFloor {
    pub found_ms: u32,
    pub floor_ms: u32,
}

impl CallLimits {
    /// The idle limit when the server config sets none: 5 min.
    pub const DEFAULT_IDLE_TIMEOUT_MS: u32 = 300_000;
    /// The rejoin window under the default idle limit: 10 min. The Mac judges a continuation by
    /// it, since it cannot read the server's config.
    pub const DEFAULT_REJOIN_WINDOW_MS: u32 = Self::DEFAULT_IDLE_TIMEOUT_MS * 2;
    /// How often a live Meet tab or huddle reader sends a heartbeat. The extension reads it from
    /// the generated `SessionHeartbeat.ts`.
    pub const SESSION_HEARTBEAT_MS: u32 = 60_000;
    /// Decision 59: under two heartbeats a live call ends idle, so the floor is three.
    pub const MIN_IDLE_TIMEOUT_MS: u32 = Self::SESSION_HEARTBEAT_MS * 3;

    /// How close to another session's end, by capture time, a sibling's newest line must be for
    /// the sibling to hold the call: two heartbeats, so one late beat does not count as dead.
    #[must_use]
    pub fn sibling_live_window(self) -> SignedDuration {
        SignedDuration::from_millis(i64::from(Self::SESSION_HEARTBEAT_MS) * 2)
    }

    /// Checks an idle limit from config against the floor. The config validates with this
    /// once, at start, and builds the limits with [`from_idle_timeout_ms`](Self::from_idle_timeout_ms).
    ///
    /// # Errors
    /// [`IdleTimeoutBelowFloor`] for a limit under [`MIN_IDLE_TIMEOUT_MS`](Self::MIN_IDLE_TIMEOUT_MS)
    /// with [`IdleFloor::Heartbeats`].
    pub const fn check_idle_timeout_ms(
        idle_timeout_ms: u32,
        floor: IdleFloor,
    ) -> Result<(), IdleTimeoutBelowFloor> {
        match floor {
            IdleFloor::Heartbeats if idle_timeout_ms < Self::MIN_IDLE_TIMEOUT_MS => {
                Err(IdleTimeoutBelowFloor {
                    found_ms: idle_timeout_ms,
                    floor_ms: Self::MIN_IDLE_TIMEOUT_MS,
                })
            }
            IdleFloor::Heartbeats | IdleFloor::DrillOverride => Ok(()),
        }
    }

    #[must_use]
    pub fn from_idle_timeout_ms(idle_timeout_ms: u32) -> Self {
        Self {
            idle_timeout: SignedDuration::from_millis(i64::from(idle_timeout_ms)),
        }
    }

    #[must_use]
    pub fn idle_timeout(self) -> SignedDuration {
        self.idle_timeout
    }

    #[must_use]
    pub fn rejoin_window(self) -> SignedDuration {
        self.idle_timeout * 2
    }
}

impl Default for CallLimits {
    fn default() -> Self {
        Self::from_idle_timeout_ms(Self::DEFAULT_IDLE_TIMEOUT_MS)
    }
}
