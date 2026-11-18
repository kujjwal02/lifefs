//! Google Calendar as a lifefs source (F12, mrec 7.1 and 7.2, decision 13).
//!
//! - [`OAuthClient`] and [`sign_in`]: the "Desktop app" OAuth client, authorization code with
//!   PKCE and a loopback redirect. The caller stores the refresh token in the secrets table.
//! - [`GoogleCalendar`]: one signed-in account as a [`lifefs_source_sdk::Source`]. Each event
//!   version is one observation; a revoked token is `SourceError::NeedsAuth`.
//! - [`latest_events`] and [`match_call`]: pure functions over stored events. Matching never
//!   calls Google.
//!
//! The source kind is `google-calendar`. Until `SourceKind::GoogleCalendar` exists in core,
//! [`source_kind`] parses the name at run time.

mod api;
mod event;
mod matching;
mod meet_code;
mod oauth;
mod sign_in;
mod source;

use lifefs_core::{SourceKind, UnknownVariant};

pub use event::{CalendarEvent, EventStatus, InviteResponse, Invitee, latest_events};
pub use matching::{CalendarMatch, CallWindow, MatchRank, MatchedEvent, NoMatchReason, match_call};
pub use meet_code::MeetCode;
pub use oauth::{OAuthClient, OAuthClientError};
pub use sign_in::{SignInError, SignedIn, sign_in};
pub use source::{CalendarCursor, GoogleCalendar};

/// The stored name of this source's kind.
pub const SOURCE_KIND_NAME: &str = "google-calendar";

/// The kind this source stores under.
///
/// # Errors
/// [`UnknownVariant`] until core gains `SourceKind::GoogleCalendar`; replace this function with
/// the variant then.
pub fn source_kind() -> Result<SourceKind, UnknownVariant> {
    SOURCE_KIND_NAME.parse()
}
