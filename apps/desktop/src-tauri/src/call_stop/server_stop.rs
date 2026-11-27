//! Where one menu Stop stands with the server. The Mac stops capturing at the press, before the
//! server is asked, so this lifecycle covers only the server's record of the Stop: it is owed
//! until the server ends the call at the press time, or refuses the Stop for good, or the owner
//! resumes the call from the menu first.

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
    /// The Mac stopped the call; the server has not recorded the Stop yet. `faults` counts the
    /// server's error answers, not the tries it did not answer.
    Owed { faults: u32 },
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

/// What moves a menu Stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopEvent {
    /// The server answered one try.
    Answered(ServerAnswer),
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
    pub const PRESSED: Self = Self::Owed { faults: 0 };

    #[must_use]
    pub const fn step(self, event: StopEvent) -> Self {
        match (self, event) {
            (Self::Owed { .. }, StopEvent::Answered(ServerAnswer::Recorded)) => Self::Recorded,
            (Self::Owed { .. }, StopEvent::Answered(ServerAnswer::Refused)) => Self::Refused,
            (Self::Owed { faults }, StopEvent::Answered(ServerAnswer::Faulted)) => {
                if faults + 1 >= MAX_SERVER_FAULTS {
                    Self::Refused
                } else {
                    Self::Owed { faults: faults + 1 }
                }
            }
            (
                Self::Owed { .. } | Self::Recorded | Self::Refused | Self::Resumed,
                StopEvent::ResumePressed,
            ) => Self::Resumed,
            (Self::Owed { .. }, StopEvent::Answered(ServerAnswer::Unanswered))
            | (
                Self::Recorded | Self::Refused | Self::Resumed,
                StopEvent::Answered(
                    ServerAnswer::Recorded
                    | ServerAnswer::Unanswered
                    | ServerAnswer::Faulted
                    | ServerAnswer::Refused,
                ),
            ) => self,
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
            Self::Answered(answer) => answer.name(),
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
                // The server's own database is down: as good as no answer.
                (StatusCode::SERVICE_UNAVAILABLE, _) => Self::Unanswered,
                // Also a session's 404: its lines may wait in the outbox, and a count gives up on
                // one that never arrives.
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
            Self::Refused => "refused",
        }
    }
}
