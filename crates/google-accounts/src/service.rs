//! The Google accounts service: reads, health, refresh tokens and the OAuth client. The writes
//! are in `writes.rs`.

use std::sync::Arc;

use jiff::Timestamp;
use lifefs_core::{
    AuthProblem, DriveCopy, GoogleEmail, GoogleUse, GrantToken, SourceConnection,
    SourceConnectionEvent, SourceKind, UseSwitch,
};
use lifefs_google_oauth::{OAuthClient, RevokeEndpoint};
use lifefs_settings::{SecretSlot, SecretValue, Settings, SettingsService};
use lifefs_source_sdk::{ConnectionKey, SourceRepository as _, StoredConnection};
use lifefs_store::google_accounts::{DriveConnectionWrite, GoogleAccount, GrantSharing};
use lifefs_store::{GoogleRows, Store};
use tokio::sync::watch;

use crate::AccountsError;
use crate::revoke::TokenRevoker;
use crate::uses::{KEEPER_SCOPE, UseHealth, holds_scope, keeper_health, use_health};

/// One account with the health of each use.
#[derive(Debug, Clone)]
pub struct AccountHealth {
    pub account: GoogleAccount,
    pub calendar: UseHealth,
    pub drive_playback: UseHealth,
    /// When a calendar pull for the account last finished. `None` before the first one.
    pub calendar_synced_at: Option<Timestamp>,
    /// Whether a grant allows writing to the account's Drive, which the Drive copy needs.
    pub can_keep_recordings: bool,
    /// Whether lifefs holds a token of a grant meeting-capture shares under the stored OAuth
    /// client: removing the account revokes it, which ends meeting-capture's access too.
    pub shares_grant_with_meeting_capture: bool,
}

/// The Drive copy with its keeper's Drive health, for Settings.
#[derive(Debug, Clone)]
pub enum DriveCopyHealth {
    Off,
    On {
        keeper: GoogleEmail,
        /// The keeper's `drive.file` grant and Drive connection. Shown here because the
        /// keeper's Drive playback may be off.
        health: UseHealth,
    },
}

/// A refresh token for one scope of one account, or why there is none.
#[derive(Debug)]
pub enum GrantLookup {
    Token(SecretValue),
    /// `NotSignedIn` or `MissingScope`: only a sign-in fixes it.
    Missing(AuthProblem),
}

/// Whether the OAuth client is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthClientState {
    Set { client_id: String },
    SecretMissing { client_id: String },
    NotSet,
}

/// The Google accounts over the store and the sealed secrets.
pub struct GoogleAccounts {
    pub(crate) store: Store,
    pub(crate) settings: Arc<SettingsService<Store>>,
    pub(crate) revoker: TokenRevoker,
    /// Sent once a client change commits.
    pub(crate) client_changes: watch::Sender<()>,
}

impl GoogleAccounts {
    /// # Errors
    /// [`AccountsError::Client`] when the HTTP client for Google's revoke cannot be built.
    pub fn new(store: Store, settings: Arc<SettingsService<Store>>) -> Result<Self, AccountsError> {
        Ok(Self {
            store,
            revoker: TokenRevoker {
                settings: Arc::clone(&settings),
                endpoint: RevokeEndpoint::new()?,
            },
            settings,
            client_changes: watch::Sender::new(()),
        })
    }

    /// Hears each OAuth client change once its write commits and before its revoke starts. A
    /// process that caches what the old grants opened, such as a waiting sign-in or a Drive
    /// access token, drops it on each change.
    #[must_use]
    pub fn subscribe_client_changes(&self) -> watch::Receiver<()> {
        self.client_changes.subscribe()
    }

    /// Every account in match order, with each use's health, and the Drive copy. A client id
    /// stored without its secret refuses every use that is on, so a calendar pull that cannot
    /// run shows on each account.
    ///
    /// # Errors
    /// [`AccountsError::Store`] or [`AccountsError::Settings`].
    pub async fn accounts(&self) -> Result<(Vec<AccountHealth>, DriveCopyHealth), AccountsError> {
        let client = self.oauth_client_state().await?;
        let accounts = self.store.google_accounts().await?;
        let calendar_connections = self.store.connections().await?;
        let drive_connections = self.store.google_drive_connections().await?;
        let drive_copy = self.store.drive_copy().await?;
        Ok(health_of(
            &client,
            &accounts,
            &calendar_connections,
            &drive_connections,
            drive_copy,
        ))
    }

    /// [`Self::accounts`] over rows the caller read in one transaction with the other rows it
    /// shows, so the accounts agree with them. The caller parses the settings, so a settings row
    /// that does not parse fails the caller's settings part, and this one names only the secret.
    ///
    /// # Errors
    /// [`AccountsError::Settings`] when the client secret does not open.
    pub fn accounts_in(
        &self,
        settings: &Settings,
        calendar_connections: &[(ConnectionKey, StoredConnection)],
        google: &GoogleRows,
    ) -> Result<(Vec<AccountHealth>, DriveCopyHealth), AccountsError> {
        let client = match settings.google.client_id.clone() {
            None => OAuthClientState::NotSet,
            Some(client_id) => {
                let secret = self.settings.open_sealed(
                    &SecretSlot::GoogleClientSecret,
                    google.client_secret.clone(),
                )?;
                match secret {
                    Some(_) => OAuthClientState::Set { client_id },
                    None => OAuthClientState::SecretMissing { client_id },
                }
            }
        };
        Ok(health_of(
            &client,
            &google.accounts,
            calendar_connections,
            &google.drive_connections,
            google.drive_copy.clone(),
        ))
    }

    /// The accounts the calendar source pulls and the match order: Calendar on, in order.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn calendar_accounts(&self) -> Result<Vec<String>, AccountsError> {
        Ok(self.store.calendar_match_order().await?)
    }

    /// The accounts whose Drive playback is on, in match order.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn playback_accounts(&self) -> Result<Vec<GoogleAccount>, AccountsError> {
        let accounts = self.store.google_accounts().await?;
        Ok(accounts
            .into_iter()
            .filter(|account| account.drive_playback == UseSwitch::On)
            .collect())
    }

    /// The Drive copy: off, or on to the keeper.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn drive_copy(&self) -> Result<DriveCopy, AccountsError> {
        Ok(self.store.drive_copy().await?)
    }

    /// The refresh token of `email` that holds `scope`: the account's own grant first, then a
    /// split Drive grant from before one sign-in covered every use.
    ///
    /// # Errors
    /// [`AccountsError::Store`], or [`AccountsError::Settings`] when the secret does not open.
    pub async fn refresh_token_for(
        &self,
        email: &str,
        scope: &str,
    ) -> Result<GrantLookup, AccountsError> {
        let Some(account) = self.store.google_account(email).await? else {
            return Ok(GrantLookup::Missing(AuthProblem::NotSignedIn));
        };
        let holding = account
            .grants
            .iter()
            .find(|grant| grant.scopes.iter().any(|held| held == scope));
        let Some(grant) = holding else {
            let problem = if account.grants.is_empty() {
                AuthProblem::NotSignedIn
            } else {
                AuthProblem::MissingScope
            };
            return Ok(GrantLookup::Missing(problem));
        };
        let slot = token_slot(grant.token, account.email.as_str().to_owned());
        Ok(match self.settings.secret(&slot).await? {
            Some(token) => GrantLookup::Token(token),
            None => GrantLookup::Missing(AuthProblem::NotSignedIn),
        })
    }

    /// Moves the Drive connection of `email`. `None` when nothing was written.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn record_drive_event(
        &self,
        email: &str,
        event: &SourceConnectionEvent,
    ) -> Result<Option<DriveConnectionWrite>, AccountsError> {
        Ok(self.store.apply_google_drive_event(email, event).await?)
    }

    /// Whether the OAuth client id and its secret are stored. Never reads the secret's value
    /// out of this module.
    ///
    /// # Errors
    /// [`AccountsError::Settings`].
    pub async fn oauth_client_state(&self) -> Result<OAuthClientState, AccountsError> {
        let Some(client_id) = self.settings.settings().await?.google.client_id else {
            return Ok(OAuthClientState::NotSet);
        };
        let secret = self
            .settings
            .secret(&SecretSlot::GoogleClientSecret)
            .await?;
        Ok(match secret {
            Some(_) => OAuthClientState::Set { client_id },
            None => OAuthClientState::SecretMissing { client_id },
        })
    }

    /// The OAuth client from settings `google.client_id` and the `google_client_secret` secret.
    ///
    /// # Errors
    /// [`AccountsError::ClientNotSet`] when either is missing, [`AccountsError::Settings`], or
    /// [`AccountsError::Client`] when the HTTP client cannot be built.
    pub async fn oauth_client(&self) -> Result<OAuthClient, AccountsError> {
        let client_id = self
            .settings
            .settings()
            .await?
            .google
            .client_id
            .ok_or(AccountsError::ClientNotSet)?;
        let client_secret = self
            .settings
            .secret(&SecretSlot::GoogleClientSecret)
            .await?
            .ok_or(AccountsError::ClientNotSet)?;
        Ok(OAuthClient::new(
            client_id,
            client_secret.expose().to_owned(),
        )?)
    }
}

/// `health` as the stored OAuth client allows it. Without the client secret no token refresh
/// or sign-in can work, so every use that is on needs the client fixed first. A client id that
/// is not set at all is the client form's prompt, not an account's problem.
fn under_client(client: &OAuthClientState, health: UseHealth) -> UseHealth {
    match (client, health) {
        (
            OAuthClientState::SecretMissing { .. },
            UseHealth::NeedsSignIn(_) | UseHealth::NotChecked | UseHealth::Connection(_),
        ) => UseHealth::NeedsSignIn(AuthProblem::ClientRefused),
        (OAuthClientState::SecretMissing { .. }, UseHealth::Off)
        | (OAuthClientState::Set { .. } | OAuthClientState::NotSet, _) => health,
    }
}

/// The secret slot that holds a grant's refresh token.
pub(crate) const fn token_slot(token: GrantToken, account: String) -> SecretSlot {
    match token {
        GrantToken::Account => SecretSlot::GoogleRefreshToken { account },
        GrantToken::SplitDrive => SecretSlot::DriveRefreshToken { account },
    }
}

/// The health of each account and of the Drive copy, from rows already read.
fn health_of(
    client: &OAuthClientState,
    accounts: &[GoogleAccount],
    calendar_connections: &[(ConnectionKey, StoredConnection)],
    drive_connections: &[(String, SourceConnection)],
    drive_copy: DriveCopy,
) -> (Vec<AccountHealth>, DriveCopyHealth) {
    let drive_of = |account: &GoogleAccount| {
        drive_connections
            .iter()
            .find(|(email, _)| account.email.is_spelled(email))
            .map(|(_, connection)| *connection)
    };
    let copy_health = match drive_copy {
        DriveCopy::Off => DriveCopyHealth::Off,
        DriveCopy::On { keeper } => {
            let stored = accounts.iter().find(|account| account.email == keeper);
            DriveCopyHealth::On {
                health: under_client(
                    client,
                    stored.map_or(
                        UseHealth::NeedsSignIn(AuthProblem::NotSignedIn),
                        |account| keeper_health(account, drive_of(account)),
                    ),
                ),
                keeper,
            }
        }
    };
    let healths = accounts
        .iter()
        .map(|account| {
            let calendar = calendar_connections.iter().find(|(key, _)| {
                key.kind == SourceKind::GoogleCalendar && account.email.is_spelled(&key.account)
            });
            let drive = drive_of(account);
            AccountHealth {
                calendar: under_client(
                    client,
                    use_health(
                        account,
                        GoogleUse::Calendar,
                        calendar.map(|(_, stored)| stored.state),
                    ),
                ),
                drive_playback: under_client(
                    client,
                    use_health(account, GoogleUse::DrivePlayback, drive),
                ),
                calendar_synced_at: calendar.and_then(|(_, stored)| stored.last_success_at),
                can_keep_recordings: holds_scope(account, KEEPER_SCOPE),
                shares_grant_with_meeting_capture: match account.sharing {
                    GrantSharing::SharedWithMeetingCapture => !account.grants.is_empty(),
                    GrantSharing::NotShared => false,
                },
                account: account.clone(),
            }
        })
        .collect();
    (healths, copy_health)
}
