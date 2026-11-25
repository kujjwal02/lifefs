//! The Google Drive rows of the route table: the archive's token and connection, and Drive
//! playback's ticket and stream routes.

use lifefs_core::TokenScope;

use super::{Credential, DEVICE_OR_MAIN_WINDOW};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveRoute {
    /// The archive step's `drive.file` token.
    Token,
    /// The archive's Drive connection, for Settings.
    Connection,
    IssueStreamTicket,
    RenewStreamTicket,
    /// The bytes of one meeting file, opened by its stream ticket.
    StreamMedia,
    /// Whether the grant can stream meeting-capture's uploads, for Settings.
    StreamAccess,
}

impl DriveRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::Connection | Self::StreamMedia | Self::StreamAccess => "GET",
            Self::Token | Self::IssueStreamTicket | Self::RenewStreamTicket => "POST",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::Token => "/google/drive/token",
            Self::Connection => "/google/drive/connection",
            Self::IssueStreamTicket => "/meetings/{meeting_id}/media/{file}/ticket",
            Self::RenewStreamTicket => "/meetings/{meeting_id}/media/{file}/ticket/renewal",
            Self::StreamMedia => "/meetings/{meeting_id}/media/{file}/stream",
            Self::StreamAccess => "/google/drive/stream-access",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            // A Google token that writes to the owner's Drive: the owner's device only.
            Self::Token => &[TokenScope::Device],
            // Settings reads the Drive sign-in state with the device token; the main window
            // shows it too. Never an agent.
            Self::Connection | Self::StreamAccess => DEVICE_OR_MAIN_WINDOW,
            // A ticket opens one recording file in the owner's Drive: the main window's player.
            Self::IssueStreamTicket | Self::RenewStreamTicket => &[TokenScope::MainWindow],
            // No token opens it: its stream ticket does.
            Self::StreamMedia => &[],
        }
    }

    /// A `<video src>` cannot send a header, so the stream takes its ticket in the query.
    pub(super) const fn credential(self) -> Credential {
        match self {
            Self::StreamMedia => Credential::StreamTicket,
            Self::Token
            | Self::Connection
            | Self::IssueStreamTicket
            | Self::RenewStreamTicket
            | Self::StreamAccess => Credential::Bearer,
        }
    }
}
