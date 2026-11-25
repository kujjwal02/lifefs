//! The app's own `lifefs-server` process as its keeper sees it: one enum with a pure `step`. A
//! server that exits soon after its start waits longer before the next spawn, up to a minute. A
//! start that cannot work until the user acts, such as a taken port, ends in `Failed`, and so do
//! starts that keep failing. A server that stops answering `/health` is killed and started again.

use std::time::{Duration, Instant};

/// A server that ran this long was healthy, so its next restart is quick again.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
const LONGEST_WAIT_SECS: u64 = 60;
/// Failed starts in a row before the keeper gives up: about two minutes of waits.
const MAX_FAILED_STARTS: u8 = 7;
/// A first start may wait a minute for a leftover server's folder, then gives initdb and the
/// Postgres start up to two minutes each.
const START_DEADLINE: Duration = Duration::from_secs(300);
/// Health checks in a row a running server may miss before it is killed.
const MAX_MISSED_CHECKS: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerHost {
    /// Due to be spawned now.
    Due {
        failed_starts: u8,
    },
    /// Spawned; `/health` has not answered yet. A first start sets up the database here.
    Starting {
        failed_starts: u8,
        since: Instant,
    },
    /// `/health` answered. `missed_checks` counts the checks since that got no answer.
    Ready {
        failed_starts: u8,
        since: Instant,
        missed_checks: u8,
    },
    /// It stopped answering, or never answered by `START_DEADLINE`. The keeper kills it.
    Unresponsive {
        failed_starts: u8,
    },
    /// Exited or failed to spawn; spawned again at `until`.
    Restarting {
        failed_starts: u8,
        until: Instant,
    },
    /// A start cannot work until the user acts. Nothing is spawned again until the next launch.
    Failed(StartRefusal),
    /// The app is quitting and the server is stopping.
    Stopping,
    Stopped,
}

/// Why the keeper starts no server until the next launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartRefusal {
    /// Another program listens on the server's port.
    PortTaken { port: u16 },
    /// The bundle holds no `lifefs-server`.
    ServerMissing,
    /// The bundle holds no pgvector library or scripts.
    PgvectorMissing,
    /// The server's folder or config file could not be written.
    ConfigUnwritable,
    /// `MAX_FAILED_STARTS` starts in a row exited or never answered.
    KeepsExiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerHostEvent {
    Spawned {
        at: Instant,
    },
    SpawnFailed {
        at: Instant,
    },
    Refused(StartRefusal),
    Answered {
        at: Instant,
    },
    /// A health check got no answer.
    Unanswered {
        at: Instant,
    },
    Exited {
        at: Instant,
    },
    WaitEnded,
    AppQuit,
}

/// An event the state does not take. The keeper logs it and keeps the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusedServerEvent {
    pub from: ServerHost,
    pub event: ServerHostEvent,
}

impl ServerHost {
    /// The next state.
    ///
    /// # Errors
    ///
    /// Returns `RefusedServerEvent` for an event the state does not take, such as an exit while
    /// no server runs, or a spawn after the quit.
    pub fn step(self, event: ServerHostEvent) -> Result<Self, RefusedServerEvent> {
        let next = match self {
            Self::Due { failed_starts } => Self::after_due(failed_starts, event),
            Self::Starting {
                failed_starts,
                since,
            } => Self::after_starting(failed_starts, since, event),
            Self::Ready {
                failed_starts,
                since,
                missed_checks,
            } => Self::after_ready(failed_starts, since, missed_checks, event),
            Self::Unresponsive { failed_starts } => Self::after_unresponsive(failed_starts, event),
            Self::Restarting { failed_starts, .. } => Self::after_restarting(failed_starts, event),
            Self::Failed(_) | Self::Stopping | Self::Stopped => self.after_ending(event),
        };
        next.ok_or(RefusedServerEvent { from: self, event })
    }

    fn after_due(failed_starts: u8, event: ServerHostEvent) -> Option<Self> {
        match event {
            ServerHostEvent::Spawned { at } => Some(Self::Starting {
                failed_starts,
                since: at,
            }),
            ServerHostEvent::SpawnFailed { at } => Some(restarting(failed_starts, at)),
            ServerHostEvent::Refused(refusal) => Some(Self::Failed(refusal)),
            ServerHostEvent::AppQuit => Some(Self::Stopping),
            ServerHostEvent::Answered { .. }
            | ServerHostEvent::Unanswered { .. }
            | ServerHostEvent::Exited { .. }
            | ServerHostEvent::WaitEnded => None,
        }
    }

    fn after_starting(failed_starts: u8, since: Instant, event: ServerHostEvent) -> Option<Self> {
        match event {
            ServerHostEvent::Answered { at } => Some(Self::Ready {
                failed_starts,
                since: at,
                missed_checks: 0,
            }),
            ServerHostEvent::Unanswered { at } => {
                Some(if at.duration_since(since) >= START_DEADLINE {
                    Self::Unresponsive { failed_starts }
                } else {
                    Self::Starting {
                        failed_starts,
                        since,
                    }
                })
            }
            ServerHostEvent::Exited { at } => Some(restarting(failed_starts, at)),
            ServerHostEvent::AppQuit => Some(Self::Stopping),
            ServerHostEvent::Spawned { .. }
            | ServerHostEvent::SpawnFailed { .. }
            | ServerHostEvent::Refused(_)
            | ServerHostEvent::WaitEnded => None,
        }
    }

    fn after_ready(
        failed_starts: u8,
        since: Instant,
        missed_checks: u8,
        event: ServerHostEvent,
    ) -> Option<Self> {
        let ready = |missed_checks| Self::Ready {
            failed_starts,
            since,
            missed_checks,
        };
        match event {
            ServerHostEvent::Answered { .. } => Some(ready(0)),
            ServerHostEvent::Unanswered { at } => Some(match missed_checks.saturating_add(1) {
                MAX_MISSED_CHECKS.. => Self::Unresponsive {
                    failed_starts: failed_starts_after(failed_starts, since, at),
                },
                missed => ready(missed),
            }),
            ServerHostEvent::Exited { at } => Some(restarting(
                failed_starts_after(failed_starts, since, at),
                at,
            )),
            ServerHostEvent::AppQuit => Some(Self::Stopping),
            ServerHostEvent::Spawned { .. }
            | ServerHostEvent::SpawnFailed { .. }
            | ServerHostEvent::Refused(_)
            | ServerHostEvent::WaitEnded => None,
        }
    }

    fn after_unresponsive(failed_starts: u8, event: ServerHostEvent) -> Option<Self> {
        match event {
            ServerHostEvent::Exited { at } => Some(restarting(failed_starts, at)),
            ServerHostEvent::AppQuit => Some(Self::Stopping),
            ServerHostEvent::Spawned { .. }
            | ServerHostEvent::SpawnFailed { .. }
            | ServerHostEvent::Refused(_)
            | ServerHostEvent::Answered { .. }
            | ServerHostEvent::Unanswered { .. }
            | ServerHostEvent::WaitEnded => None,
        }
    }

    const fn after_restarting(failed_starts: u8, event: ServerHostEvent) -> Option<Self> {
        match event {
            ServerHostEvent::WaitEnded => Some(Self::Due { failed_starts }),
            ServerHostEvent::AppQuit => Some(Self::Stopping),
            ServerHostEvent::Spawned { .. }
            | ServerHostEvent::SpawnFailed { .. }
            | ServerHostEvent::Refused(_)
            | ServerHostEvent::Answered { .. }
            | ServerHostEvent::Unanswered { .. }
            | ServerHostEvent::Exited { .. } => None,
        }
    }

    /// `Failed` ends at the quit; `Stopping` ends when the server has exited.
    const fn after_ending(self, event: ServerHostEvent) -> Option<Self> {
        match (self, event) {
            (Self::Failed(_), ServerHostEvent::AppQuit)
            | (Self::Stopping, ServerHostEvent::Exited { .. }) => Some(Self::Stopped),
            (
                Self::Due { .. }
                | Self::Starting { .. }
                | Self::Ready { .. }
                | Self::Unresponsive { .. }
                | Self::Restarting { .. }
                | Self::Failed(_)
                | Self::Stopping
                | Self::Stopped,
                ServerHostEvent::Spawned { .. }
                | ServerHostEvent::SpawnFailed { .. }
                | ServerHostEvent::Refused(_)
                | ServerHostEvent::Answered { .. }
                | ServerHostEvent::Unanswered { .. }
                | ServerHostEvent::Exited { .. }
                | ServerHostEvent::WaitEnded
                | ServerHostEvent::AppQuit,
            ) => None,
        }
    }

    /// The state's name, for the `lifecycle.from` and `lifecycle.to` log fields.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Due { .. } => "due",
            Self::Starting { .. } => "starting",
            Self::Ready { .. } => "ready",
            Self::Unresponsive { .. } => "unresponsive",
            Self::Restarting { .. } => "restarting",
            Self::Failed(_) => "failed",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
        }
    }
}

impl ServerHostEvent {
    /// The event's name, for the `lifecycle.event` log field.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Spawned { .. } => "spawned",
            Self::SpawnFailed { .. } => "spawn_failed",
            Self::Refused(_) => "refused",
            Self::Answered { .. } => "answered",
            Self::Unanswered { .. } => "unanswered",
            Self::Exited { .. } => "exited",
            Self::WaitEnded => "wait_ended",
            Self::AppQuit => "app_quit",
        }
    }
}

/// A server that was ready since `since` and ended at `at`: one that ran `HEALTHY_AFTER` or
/// more starts the count again.
fn failed_starts_after(failed_starts: u8, since: Instant, at: Instant) -> u8 {
    if at.duration_since(since) >= HEALTHY_AFTER {
        0
    } else {
        failed_starts
    }
}

/// 1, 2, 4 s and on, to a minute. After `MAX_FAILED_STARTS` in a row, no more starts.
fn restarting(failed_starts: u8, at: Instant) -> ServerHost {
    if failed_starts >= MAX_FAILED_STARTS {
        return ServerHost::Failed(StartRefusal::KeepsExiting);
    }
    let wait_secs = 1_u64
        .checked_shl(u32::from(failed_starts))
        .map_or(LONGEST_WAIT_SECS, |secs| secs.min(LONGEST_WAIT_SECS));
    ServerHost::Restarting {
        failed_starts: failed_starts.saturating_add(1),
        until: at + Duration::from_secs(wait_secs),
    }
}
