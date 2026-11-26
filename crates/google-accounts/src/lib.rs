//! Google accounts (decision 109): any number of accounts, keyed by email. Each account has its
//! uses as switches (Calendar, Drive playback), a refresh token sealed in the secrets table with
//! the scopes Google granted, and a place in the calendar match order. The Drive copy of call
//! media is off, or on to one account, the keeper.
//!
//! - [`GoogleAccounts`]: reads with each use's health, refresh tokens by scope, the OAuth
//!   client, and every write. The server and the CLI both go through it.
//! - [`SignIns`]: the sign-in the app starts through the server. The PKCE loopback flow is
//!   `lifefs_google_oauth::start_sign_in`, which the CLI's `sign_in` runs too.
//! - [`sign_in_flow`]: that sign-in's lifecycle, one enum and a pure `step`.

mod client;
mod reconcile;
mod revoke;
mod service;
pub mod sign_in_flow;
mod sign_ins;
pub mod uses;
mod writes;

pub use client::{ClientWrite, DroppedTokens, DroppedTokensRevoke};
pub use reconcile::GrantsReconciled;
pub use revoke::RevokeOutcome;
pub use service::{AccountHealth, DriveCopyHealth, GoogleAccounts, GrantLookup, OAuthClientState};
pub use sign_ins::{SignIns, StartedSignIn};
pub use writes::{AccountChange, RecordedAccount, Removal, SignInAsk, SignInNeeded};

/// Every failure names its cause, never a token, a code or an email.
#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("the Google OAuth client id or its google_client_secret secret is not set")]
    ClientNotSet,
    #[error("the Google OAuth client could not be set up: {0}")]
    Client(#[from] lifefs_google_oauth::OAuthClientError),
    #[error("could not listen for Google's redirect on 127.0.0.1")]
    Listen,
    #[error("the Google OAuth client changed during the sign-in; its token was not stored")]
    ClientChanged,
    #[error("Google named an account that is no email address; its token was not stored")]
    NotAnEmail,
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    #[error(transparent)]
    Settings(#[from] lifefs_settings::SettingsError),
}

impl AccountsError {
    /// The closed kind a log line names.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ClientNotSet => "google_accounts.client_not_set",
            Self::Client(_) => "google_accounts.client_setup",
            Self::Listen => "google_accounts.listen",
            Self::ClientChanged => "google_accounts.client_changed",
            Self::NotAnEmail => "google_accounts.not_an_email",
            Self::Store(_) => "google_accounts.store",
            Self::Settings(_) => "google_accounts.settings",
        }
    }
}
