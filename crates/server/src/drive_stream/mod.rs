//! Drive playback: the main window's player streams a meeting file that only Google Drive holds,
//! through the server. The window asks a ticket for one file ([`ticket_routes`]), puts it in a
//! `<video src>`, and the stream route ([`stream_route`]) passes each `Range` to Drive with the
//! server's token. The refresh token and the access tokens never leave the server.

mod locate;
mod probe;
mod readers;
pub mod stream_route;
pub mod ticket_routes;
mod tickets;

use std::sync::Arc;

use lifefs_core::MeetingId;
use lifefs_google_accounts::GoogleAccounts;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::access::{ApiRoute, DriveRoute};
use crate::app::{AppState, guarded};

pub use readers::DriveReadScope;

use readers::DriveReaders;
use tickets::StreamTickets;

/// The live stream tickets and the Drive clients that read for them. One per server.
pub struct DriveStream {
    tickets: StreamTickets,
    readers: DriveReaders,
}

/// The ticket, renewal, stream and stream-access routes, each behind its own guard.
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::IssueStreamTicket),
            routes!(ticket_routes::issue_stream_ticket),
        ))
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::RenewStreamTicket),
            routes!(ticket_routes::renew_stream_ticket),
        ))
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::StreamMedia),
            routes!(stream_route::stream_drive_media),
        ))
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::StreamAccess),
            routes!(ticket_routes::drive_stream_access),
        ))
}

impl DriveStream {
    #[must_use]
    pub fn new(accounts: Arc<GoogleAccounts>) -> Self {
        Self {
            tickets: StreamTickets::default(),
            readers: DriveReaders::new(accounts),
        }
    }

    /// Ends the streams `account` reads and drops its Drive clients: the account was removed or
    /// its Drive playback switched off.
    pub fn forget_account(&self, account: &str) {
        self.tickets.revoke_account(account);
        self.readers.forget_account(account);
    }

    /// Ends every stream and drops every Drive client: the OAuth client changed, so every token
    /// is gone.
    pub fn forget_every_account(&self) {
        self.tickets.revoke_all();
        self.readers.forget_all();
    }

    /// Ends the stream of every file of a deleted meeting.
    pub fn revoke_meeting(&self, meeting: MeetingId) {
        self.tickets.revoke_meeting(meeting);
    }
}
