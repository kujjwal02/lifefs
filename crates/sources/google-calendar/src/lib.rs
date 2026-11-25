//! Google Calendar as a lifefs source (F12, mrec 7.1 and 7.2, decision 13).
//!
//! - [`OAuthClient`] and [`sign_in`]: the "Desktop app" OAuth client, authorization code with
//!   PKCE and a loopback redirect. The caller stores the refresh token in the secrets table.
//!   [`account_of`] reads which account an imported refresh token belongs to.
//! - [`GoogleCalendar`]: one signed-in account as a [`lifefs_source_sdk::Source`]. Each event
//!   version is one observation; a revoked token is `SourceError::NeedsAuth`.
//! - [`latest_events`] and [`match_call`]: pure functions over stored events. Matching never
//!   calls Google.
//!
//! The source kind is `SourceKind::GoogleCalendar` (`google-calendar`).

mod api;
mod event;
mod matching;
mod meet_code;
mod oauth;
pub mod scopes;
mod sign_in;
mod source;

pub use event::{CalendarEvent, EventStatus, InviteResponse, Invitee, latest_events};
pub use matching::{CalendarMatch, CallWindow, MatchRank, MatchedEvent, NoMatchReason, match_call};
pub use meet_code::MeetCode;
pub use oauth::{NarrowedAccessToken, OAuthClient, OAuthClientError};
pub use sign_in::{GoogleGrant, GrantOwner, SignInError, SignedIn, account_of, sign_in};
pub use source::{CalendarCursor, GoogleCalendar};
