//! Google Calendar as a lifefs source (F12, mrec 7.1 and 7.2, decision 13).
//!
//! - [`GoogleCalendar`]: one signed-in account as a [`lifefs_source_sdk::Source`]. Each event
//!   version is one observation; a revoked token is `SourceError::NeedsAuth`. The OAuth client,
//!   scopes and sign-in come from `lifefs-google-oauth`.
//! - [`latest_events`] and [`match_call`]: pure functions over stored events. Matching never
//!   calls Google.
//!
//! The source kind is `SourceKind::GoogleCalendar` (`google-calendar`).

mod api;
mod event;
mod matching;
mod meet_code;
mod source;

pub use event::{CalendarEvent, EventStatus, InviteResponse, Invitee, latest_events};
pub use matching::{CalendarMatch, CallWindow, MatchRank, MatchedEvent, NoMatchReason, match_call};
pub use meet_code::MeetCode;
pub use source::{CalendarCursor, GoogleCalendar};
