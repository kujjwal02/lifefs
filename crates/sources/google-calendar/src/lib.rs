//! Google Calendar as a lifefs source (F12, mrec 7.1 and 7.2, decision 13).
//!
//! - [`OAuthClient`], [`start_sign_in`] and [`sign_in`]: the "Desktop app" OAuth client,
//!   authorization code with PKCE and a loopback redirect, and [`OAuthClient::revoke`]. The
//!   caller stores the refresh token in the secrets table. The Drive archive and playback use
//!   the same client and sign-in.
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
mod revoke;
pub mod scopes;
mod sign_in;
mod source;

pub use event::{CalendarEvent, EventStatus, InviteResponse, Invitee, latest_events};
pub use matching::{CalendarMatch, CallWindow, MatchRank, MatchedEvent, NoMatchReason, match_call};
pub use meet_code::MeetCode;
pub use oauth::{NarrowedAccessToken, OAuthClient, OAuthClientError};
pub use revoke::{Revocation, RevokeError};
pub use sign_in::{
    GoogleGrant, GrantOwner, PendingSignIn, SIGN_IN_TIMEOUT, SignInError, SignInRequest, SignedIn,
    account_of, sign_in, start_sign_in,
};
pub use source::{CalendarCursor, GoogleCalendar};
