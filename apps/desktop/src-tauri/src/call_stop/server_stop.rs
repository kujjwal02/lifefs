//! Where one menu Stop stands with the server. The Mac stops capturing at the press, before the
//! server is asked, so this lifecycle covers only the server's record of the Stop: it is owed
//! until the server ends the call at the press time, or refuses the Stop for good, or the owner
//! resumes the call from the menu first.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{NETWORK_SCHEDULE, PastSchedule};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::server::ServerError;

/// One menu Stop's record on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerStop {
    /// The Mac stopped the call; the server has not recorded the Stop yet. `faults` counts the
    /// server's error answers, not the tries it did not answer nor a session route's `NotDrained`.
    /// After a fault the Stop waits until `retry_from`, spaced as decision 39's network waits, so
    /// the give-up comes after a day, not after as many live reads.
    Owed { faults: u32, retry_from: Timestamp },
    /// The server ended the call, or recorded the Stop on a call already over.
    Recorded,
    /// The server has no such call, or kept failing. The Mac's stop stands; the server's call
    /// ends by its own rules.
    Refused,
    /// The owner resumed the call from the menu. An owed Stop is never sent then: the server
    /// keeps one call, paused and resumed by the session's own lines, and the Mac keeps what was
    /// said in between from leaving it (decision 104).
    Resumed,
}

/// The session route's 404 is the normal first answer in decision 118's case: the server came
/// back before the drainer uploaded the session's lines. Such a Stop is tried again at each live
/// read, since the lines arrive within seconds of the server, and given up this long after its
/// press: decision 39's span of network waits.
const NOT_DRAINED_FOR: SignedDuration = SignedDuration::from_hours(24);

/// What moves a menu Stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopEvent {
    /// The server answered one try at `at`, of the Stop pressed at `pressed_at`.
    Answered {
        answer: ServerAnswer,
        at: Timestamp,
        pressed_at: Timestamp,
    },
    ResumePressed,
}

/// How the server answered one try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAnswer {
    Recorded,
    /// No answer, or a token the user must fix: the next try may work.
    Unanswered,
    /// An error status a later try may not repeat.
    Faulted,
    /// The session route found no call of the session: its lines have not reached the server.
    NotDrained,
    /// The server can never take this Stop.
    Refused,
}

/// Which route a Stop goes to, since each reads a missing call differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopRoute {
    /// `POST /calls/{id}/stop`: a 404 means no call has the id, for good.
    Call,
    /// `POST /sessions/{source}/{id}/stop`: a 404 means the session's lines have not reached the
    /// server yet, so a later try may find its call.
    Session,
}

impl ServerStop {
    /// A Stop pressed at `pressed_at`, owed and due at once.
    #[must_use]
    pub const fn pressed(pressed_at: Timestamp) -> Self {
        Self::Owed {
            faults: 0,
            retry_from: pressed_at,
        }
    }

    /// Whether the Stop is owed and due for a try at `now`.
    #[must_use]
    pub fn is_due(self, now: Timestamp) -> bool {
        match self {
            Self::Owed { retry_from, .. } => retry_from <= now,
            Self::Recorded | Self::Refused | Self::Resumed => false,
        }
    }

    #[must_use]
    pub fn step(self, event: StopEvent) -> Self {
        match (self, event) {
            (
                Self::Owed { .. },
                StopEvent::Answered {
                    answer: ServerAnswer::Recorded,
                    ..
                },
            ) => Self::Recorded,
            (
                Self::Owed { .. },
                StopEvent::Answered {
                    answer: ServerAnswer::Refused,
                    ..
                },
            ) => Self::Refused,
            (
                Self::Owed { faults, .. },
                StopEvent::Answered {
                    answer: ServerAnswer::Faulted,
                    at,
                    ..
                },
            ) => {
                let faults = faults.saturating_add(1);
                match wait_after_fault(faults) {
                    Some(wait) => Self::Owed {
                        faults,
                        retry_from: at.saturating_add(wait).unwrap_or(at),
                    },
                    None => Self::Refused,
                }
            }
            (
                Self::Owed { .. },
                StopEvent::Answered {
                    answer: ServerAnswer::NotDrained,
                    at,
                    pressed_at,
                },
            ) => {
                if at.duration_since(pressed_at) < NOT_DRAINED_FOR {
                    self
                } else {
                    Self::Refused
                }
            }
            (
                Self::Owed { .. } | Self::Recorded | Self::Refused | Self::Resumed,
                StopEvent::ResumePressed,
            ) => Self::Resumed,
            (
                Self::Owed { .. },
                StopEvent::Answered {
                    answer: ServerAnswer::Unanswered,
                    ..
                },
            )
            | (Self::Recorded | Self::Refused | Self::Resumed, StopEvent::Answered { .. }) => self,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Owed { .. } => "owed",
            Self::Recorded => "recorded",
            Self::Refused => "refused",
            Self::Resumed => "resumed",
        }
    }
}

impl StopEvent {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Answered { answer, .. } => answer.name(),
            Self::ResumePressed => "resume_pressed",
        }
    }
}

impl ServerAnswer {
    /// The answer a failed Stop request on `route` gave.
    #[must_use]
    pub const fn of(error: &ServerError, route: StopRoute) -> Self {
        match error {
            ServerError::Transport(_)
            | ServerError::Refused(_)
            | ServerError::NoToken
            | ServerError::TokenFileExposed => Self::Unanswered,
            // A 2xx whose body did not parse: the server ended the call.
            ServerError::Reply(_) => Self::Recorded,
            ServerError::Status(status) => match (*status, route) {
                (StatusCode::NOT_FOUND, StopRoute::Call)
                | (StatusCode::UNPROCESSABLE_ENTITY, _) => Self::Refused,
                (StatusCode::NOT_FOUND, StopRoute::Session) => Self::NotDrained,
                // The server's own database is down: as good as no answer.
                (StatusCode::SERVICE_UNAVAILABLE, _) => Self::Unanswered,
                (_, StopRoute::Call | StopRoute::Session) => Self::Faulted,
            },
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Unanswered => "unanswered",
            Self::Faulted => "faulted",
            Self::NotDrained => "not_drained",
            Self::Refused => "refused",
        }
    }
}

/// The wait before the next try after `faults` server faults, by decision 39's network schedule:
/// its list, then its sweep interval up to its try count. `None` once the count is spent.
fn wait_after_fault(faults: u32) -> Option<SignedDuration> {
    let (every, max_tries) = match NETWORK_SCHEDULE.past_schedule {
        PastSchedule::RetryEvery {
            every, max_tries, ..
        }
        | PastSchedule::BackOffOnRepeat {
            every, max_tries, ..
        } => (every, max_tries),
        PastSchedule::GiveUp(_) => (Duration::ZERO, 0),
    };
    let listed = NETWORK_SCHEDULE.delays;
    let index = usize::try_from(faults)
        .unwrap_or(usize::MAX)
        .saturating_sub(1);
    let wait = match listed.get(index) {
        Some(wait) => *wait,
        None if faults < max_tries => every,
        None => return None,
    };
    SignedDuration::try_from(wait).ok()
}
