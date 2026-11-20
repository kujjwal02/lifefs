//! One read of the server or the outbox as the menu last saw it, and why a read failed.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed<T> {
    /// No answer yet since the app started.
    Loading,
    Failed(ReadFailure),
    Read(T),
}

/// Why a read failed, in the words the menu shows, so the user knows what to fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailure {
    /// No answer: the server is down or the address is wrong.
    ServerUnreachable,
    /// The server answered with an error status.
    ServerFailed,
    /// The server's reply did not parse: the app and the server disagree on a shape.
    ServerReplyUnknown,
    NoToken,
    TokenFileExposed,
    TokenRefused,
    OutboxUnreadable,
}

impl ReadFailure {
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::ServerUnreachable => "Server unreachable",
            Self::ServerFailed => "Server error: see the inspector",
            Self::ServerReplyUnknown => "Server reply not understood: update lifefs",
            Self::NoToken => "No device token: write ~/.config/lifefs/device.token",
            Self::TokenFileExposed => "Device token file is readable by others: chmod 600 it",
            Self::TokenRefused => "The server refused this Mac's device token",
            Self::OutboxUnreadable => "Uploads off: the outbox could not be read",
        }
    }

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
            Self::OutboxUnreadable => false,
        }
    }
}
