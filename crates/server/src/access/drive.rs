//! The Google Drive rows of the route table: the desktop's Drive token, and Drive playback's
//! ticket and stream routes.

use lifefs_core::TokenScope;

use super::Credential;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveRoute {
    /// The desktop Drive steps' `drive.file` token.
    Token,
    IssueStreamTicket,
    RenewStreamTicket,
    /// The bytes of one meeting file, opened by its stream ticket.
    StreamMedia,
}

impl DriveRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::StreamMedia => "GET",
            Self::Token | Self::IssueStreamTicket | Self::RenewStreamTicket => "POST",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::Token => "/google/drive/token",
            Self::IssueStreamTicket => "/meetings/{meeting_id}/media/{file}/ticket",
            Self::RenewStreamTicket => "/meetings/{meeting_id}/media/{file}/ticket/renewal",
            Self::StreamMedia => "/meetings/{meeting_id}/media/{file}/stream",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            // A Google token that writes to the owner's Drive: the owner's device only.
            Self::Token => &[TokenScope::Device],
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
            Self::Token | Self::IssueStreamTicket | Self::RenewStreamTicket => Credential::Bearer,
        }
    }
}
