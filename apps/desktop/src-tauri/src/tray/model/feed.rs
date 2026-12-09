//! One read of the server or the outbox as the menu last saw it, and why a read failed.

use crate::server::{PartRead, ServerError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed<T> {
    /// No answer yet since the app started.
    Loading,
    Failed(ReadFailure),
    Read(T),
}

impl<T> Feed<T> {
    /// A menu section from one tray summary part, shown as `shown`. A failed part fails only its
    /// own section.
    pub fn of_part<P>(part: &PartRead<P>, shown: impl FnOnce(&P) -> T) -> Self {
        match part {
            Ok(read) => Self::Read(shown(read)),
            Err(_) => Self::Failed(ReadFailure::ServerPartUnread),
        }
    }
}

/// Why a read failed. `text::read_failure` gives the words the menu shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailure {
    /// No answer: the server is down or the address is wrong.
    ServerUnreachable,
    /// The server answered with an error status.
    ServerFailed,
    /// The server's reply did not parse: the app and the server disagree on a shape.
    ServerReplyUnknown,
    /// The server answered, but could not read this section's part; its log says why. A new
    /// token or address cannot cure it.
    ServerPartUnread,
    NoToken,
    TokenFileExposed,
    TokenRefused,
    OutboxUnreadable,
}

impl ReadFailure {
    /// Whether a fixed token file or server address can cure it, so the menu offers Reconnect.
    #[must_use]
    pub const fn is_server_side(self) -> bool {
        match self {
            Self::ServerUnreachable
            | Self::ServerFailed
            | Self::ServerReplyUnknown
            | Self::NoToken
            | Self::TokenFileExposed
            | Self::TokenRefused => true,
            Self::ServerPartUnread | Self::OutboxUnreadable => false,
        }
    }

    /// Why a server read failed, as the menu says it.
    pub const fn of(error: &ServerError) -> Self {
        match error {
            ServerError::Transport(_) => Self::ServerUnreachable,
            ServerError::Status(_) => Self::ServerFailed,
            ServerError::Reply(_) => Self::ServerReplyUnknown,
            ServerError::NoToken => Self::NoToken,
            ServerError::TokenFileExposed => Self::TokenFileExposed,
            ServerError::Refused(_) => Self::TokenRefused,
        }
    }
}
