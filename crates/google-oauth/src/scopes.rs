//! The Google OAuth scopes lifefs asks for, each named once. `docs/oauth-scopes.md` says what
//! each one opens and which route narrows a token to it.

/// Read the calendar's events.
pub const CALENDAR_EVENTS_READONLY: &str =
    "https://www.googleapis.com/auth/calendar.events.readonly";

/// Only the files lifefs made in Drive: the call media archive.
pub const DRIVE_FILE: &str = "https://www.googleapis.com/auth/drive.file";

/// Read every file in Drive, never write, so the app can play recordings another app uploaded,
/// such as meeting-capture's. `drive.file` cannot see files lifefs did not make.
pub const DRIVE_READONLY: &str = "https://www.googleapis.com/auth/drive.readonly";
