//! Where one menu Stop stands with the server. The Mac stops capturing at the press, before the
//! server is asked, so this lifecycle covers only the server's record of the Stop: it is owed
//! until the server ends the call at the press time, or refuses the Stop for good.

use jiff::Timestamp;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::server::ServerError;

/// Server faults a Stop takes before it is given up: decision 39's network wait count. A
/// server that does not answer at all costs no try, since the Stop is owed until it does.
const MAX_SERVER_FAULTS: u32 = 3 + 288;

/// One menu Stop's record on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerStop {
    /// The Mac stopped the call at `pressed_at`; the server has not recorded the Stop yet.
    /// `faults` counts the server's error answers, not the tries it did not answer.
    Owed { pressed_at: Timestamp, faults: u32 },
    /// The server ended the call, or recorded the Stop on a call already over.
    Recorded,
    /// The server has no such call, or kept failing. The Mac's stop stands; the server's call
    /// ends by its own rules.
    Refused,
}

/// How the server answered one try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAnswer {
    Recorded,
    /// No answer, or a token the user must fix: the next try may work.
    Unanswered,
    /// An error status a later try may not repeat.
    Faulted,
    /// The server can never take this Stop: no call has the id.
    Refused,
}

impl ServerStop {
    #[must_use]
    pub const fn pressed(pressed_at: Timestamp) -> Self {
        Self::Owed {
            pressed_at,
            faults: 0,
        }
    }

    #[must_use]
    pub const fn step(self, answer: ServerAnswer) -> Self {
        match (self, answer) {
            (Self::Owed { .. }, ServerAnswer::Recorded) => Self::Recorded,
            (Self::Owed { .. }, ServerAnswer::Refused) => Self::Refused,
            (Self::Owed { pressed_at, faults }, ServerAnswer::Faulted) => {
                if faults + 1 >= MAX_SERVER_FAULTS {
                    Self::Refused
                } else {
                    Self::Owed {
                        pressed_at,
                        faults: faults + 1,
                    }
                }
            }
            (Self::Owed { .. }, ServerAnswer::Unanswered)
            | (
                Self::Recorded | Self::Refused,
                ServerAnswer::Recorded
                | ServerAnswer::Unanswered
                | ServerAnswer::Faulted
                | ServerAnswer::Refused,
            ) => self,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Owed { .. } => "owed",
            Self::Recorded => "recorded",
            Self::Refused => "refused",
        }
    }
}

impl ServerAnswer {
    /// The answer a failed `POST /calls/{id}/stop` gave.
    #[must_use]
    pub const fn of(error: &ServerError) -> Self {
        match error {
            ServerError::Transport(_)
            | ServerError::Refused(_)
            | ServerError::NoToken
            | ServerError::TokenFileExposed => Self::Unanswered,
            // A 2xx whose body did not parse: the server ended the call.
            ServerError::Reply(_) => Self::Recorded,
            ServerError::Status(status) => match *status {
                StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => Self::Refused,
                // The server's own database is down: as good as no answer.
                StatusCode::SERVICE_UNAVAILABLE => Self::Unanswered,
                _ => Self::Faulted,
            },
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Unanswered => "unanswered",
            Self::Faulted => "faulted",
            Self::Refused => "refused",
        }
    }
}
