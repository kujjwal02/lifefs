//! What each use needs from Google, and its health from the stored account and connection.
//! Pure: no store, no Google request.

use lifefs_core::{AuthProblem, GoogleUse, SourceConnection, UseSwitch};
use lifefs_source_google_calendar::GoogleGrant;
use lifefs_source_google_calendar::scopes::{CALENDAR_EVENTS_READONLY, DRIVE_FILE, DRIVE_READONLY};
use lifefs_store::google_accounts::GoogleAccount;

/// The scope the account that keeps recordings needs: the archive uploads with it.
pub(crate) const KEEPER_SCOPE: &str = DRIVE_FILE;

/// Every scope `google_use` needs. Drive playback reads lifefs's own archive with `drive.file`
/// and meeting-capture's uploads with `drive.readonly` (decision 107).
#[must_use]
pub(crate) const fn required_scopes(google_use: GoogleUse) -> &'static [&'static str] {
    match google_use {
        GoogleUse::Calendar => &[CALENDAR_EVENTS_READONLY],
        GoogleUse::DrivePlayback => &[DRIVE_FILE, DRIVE_READONLY],
    }
}

/// The scope group a sign-in asks to turn `google_use` on.
#[must_use]
pub const fn grant_of(google_use: GoogleUse) -> GoogleGrant {
    match google_use {
        GoogleUse::Calendar => GoogleGrant::Calendar,
        GoogleUse::DrivePlayback => GoogleGrant::Drive,
    }
}

/// The use a sign-in turns on when it asks `grant`.
#[must_use]
pub const fn use_of(grant: GoogleGrant) -> GoogleUse {
    match grant {
        GoogleGrant::Calendar => GoogleUse::Calendar,
        GoogleGrant::Drive => GoogleUse::DrivePlayback,
    }
}

/// Whether any grant of the account holds `scope`.
#[must_use]
pub fn holds_scope(account: &GoogleAccount, scope: &str) -> bool {
    account
        .grants
        .iter()
        .any(|grant| grant.scopes.iter().any(|held| held == scope))
}

/// Why the stored grants cannot serve `scopes`, or `None` when they can.
#[must_use]
pub(crate) fn grant_problem(account: &GoogleAccount, scopes: &[&str]) -> Option<AuthProblem> {
    if account.grants.is_empty() {
        return Some(AuthProblem::NotSignedIn);
    }
    let is_every_scope_held = scopes.iter().all(|scope| holds_scope(account, scope));
    (!is_every_scope_held).then_some(AuthProblem::MissingScope)
}

/// One use's health on one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseHealth {
    Off,
    /// On, but the stored grants cannot serve it: only a sign-in fixes it.
    NeedsSignIn(AuthProblem),
    /// On, with the scopes held, and no request has used the grant yet.
    NotChecked,
    /// On: the state the last request left. For Calendar, the source connection; for Drive
    /// playback, the account's Drive connection.
    Connection(SourceConnection),
}

/// The health of the Drive copy on its keeper: the keeper's `drive.file` grant, then the Drive
/// connection its token requests move. Never `Off`: only a keeper has one.
#[must_use]
pub(crate) fn keeper_health(
    account: &GoogleAccount,
    connection: Option<SourceConnection>,
) -> UseHealth {
    match grant_problem(account, &[KEEPER_SCOPE]) {
        Some(problem) => UseHealth::NeedsSignIn(problem),
        None => connection.map_or(UseHealth::NotChecked, UseHealth::Connection),
    }
}

/// The health of `google_use` on `account`, given the connection its requests move.
#[must_use]
pub(crate) fn use_health(
    account: &GoogleAccount,
    google_use: GoogleUse,
    connection: Option<SourceConnection>,
) -> UseHealth {
    match account.use_switch(google_use) {
        UseSwitch::Off => UseHealth::Off,
        UseSwitch::On => match grant_problem(account, required_scopes(google_use)) {
            Some(problem) => UseHealth::NeedsSignIn(problem),
            None => connection.map_or(UseHealth::NotChecked, UseHealth::Connection),
        },
    }
}
