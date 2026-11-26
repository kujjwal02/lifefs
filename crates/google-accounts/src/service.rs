//! The Google accounts service: reads, health, refresh tokens and the OAuth client. The writes
//! are in `writes.rs`.

use std::sync::Arc;

use jiff::Timestamp;
use lifefs_core::{
    GoogleUse, GrantToken, RecordingsKeeper, SourceConnection, SourceConnectionEvent, SourceKind,
    UseSwitch,
};
use lifefs_settings::{SecretSlot, SecretValue, SettingsCommand, SettingsService};
use lifefs_source_google_calendar::OAuthClient;
use lifefs_source_sdk::{ConnectionKey, SourceRepository as _};
use lifefs_store::Store;
use lifefs_store::google_accounts::{DriveConnectionWrite, GoogleAccount};

use crate::AccountsError;
use crate::uses::{UseHealth, use_health};

/// One account with the health of each use.
#[derive(Debug, Clone)]
pub struct AccountHealth {
    pub account: GoogleAccount,
    pub calendar: UseHealth,
    pub drive_playback: UseHealth,
    /// When a calendar pull for the account last finished. `None` before the first one.
    pub calendar_synced_at: Option<Timestamp>,
}

/// A refresh token for one scope of one account, or why there is none.
#[derive(Debug)]
pub enum GrantLookup {
    Token(SecretValue),
    /// `NotSignedIn` or `MissingScope`: only a sign-in fixes it.
    Missing(lifefs_core::AuthProblem),
}

/// Whether the OAuth client is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthClientState {
    Set { client_id: String },
    SecretMissing { client_id: String },
    NotSet,
}

/// What storing an OAuth client did to the signed-in accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientChange {
    /// The same client id: only its secret was stored again, and every grant stays.
    SameClient,
    /// Another client id: every refresh token was dropped, because Google issued them to the old
    /// client. The accounts, their switches and the keeper stay; each needs a sign-in again.
    NewClient,
}

/// The Google accounts over the store and the sealed secrets.
pub struct GoogleAccounts {
    pub(crate) store: Store,
    pub(crate) settings: Arc<SettingsService<Store>>,
}

impl GoogleAccounts {
    #[must_use]
    pub const fn new(store: Store, settings: Arc<SettingsService<Store>>) -> Self {
        Self { store, settings }
    }

    /// Every account in match order, with each use's health, and the recordings keeper.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn accounts(&self) -> Result<(Vec<AccountHealth>, RecordingsKeeper), AccountsError> {
        let accounts = self.store.google_accounts().await?;
        let calendar_connections = self.store.connections().await?;
        let drive_connections = self.store.google_drive_connections().await?;
        let keeper = self.store.recordings_keeper().await?;
        let healths = accounts
            .into_iter()
            .map(|account| {
                let calendar = calendar_connections.iter().find(|(key, _)| {
                    key.kind == SourceKind::GoogleCalendar && key.account == account.email
                });
                let drive = drive_connections
                    .iter()
                    .find(|(email, _)| *email == account.email)
                    .map(|(_, connection)| *connection);
                AccountHealth {
                    calendar: use_health(
                        &account,
                        GoogleUse::Calendar,
                        calendar.map(|(_, stored)| stored.state),
                    ),
                    drive_playback: use_health(&account, GoogleUse::DrivePlayback, drive),
                    calendar_synced_at: calendar.and_then(|(_, stored)| stored.last_success_at),
                    account,
                }
            })
            .collect();
        Ok((healths, keeper))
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

    /// The account that keeps new recordings. `media.archive_enabled` needs one: the route that
    /// turns the archive on checks this first.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn recordings_keeper(&self) -> Result<RecordingsKeeper, AccountsError> {
        Ok(self.store.recordings_keeper().await?)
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
            return Ok(GrantLookup::Missing(lifefs_core::AuthProblem::NotSignedIn));
        };
        let holding = account
            .grants
            .iter()
            .find(|grant| grant.scopes.iter().any(|held| held == scope));
        let Some(grant) = holding else {
            let problem = if account.grants.is_empty() {
                lifefs_core::AuthProblem::NotSignedIn
            } else {
                lifefs_core::AuthProblem::MissingScope
            };
            return Ok(GrantLookup::Missing(problem));
        };
        let slot = token_slot(grant.token, account.email.clone());
        Ok(match self.settings.secret(&slot).await? {
            Some(token) => GrantLookup::Token(token),
            None => GrantLookup::Missing(lifefs_core::AuthProblem::NotSignedIn),
        })
    }

    /// The Drive connection of `email`. `None` before its first Drive token request.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn drive_connection(
        &self,
        email: &str,
    ) -> Result<Option<SourceConnection>, AccountsError> {
        Ok(self.store.google_drive_connection(email).await?)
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

    /// Stores the OAuth client. `SettingsCommand::ChangeGoogleClient` validates the id (it must
    /// end in `.apps.googleusercontent.com`) and, for another id, drops the old secret and every
    /// refresh token with its grant. Then the secret is sealed.
    ///
    /// # Errors
    /// [`AccountsError::Settings`]: `Invalid` naming `google.client_id`, or a storage failure.
    pub async fn set_oauth_client(
        &self,
        client_id: String,
        client_secret: &SecretValue,
    ) -> Result<ClientChange, AccountsError> {
        let current = self.settings.settings().await?.google.client_id;
        let change = if current.as_deref() == Some(client_id.as_str()) {
            ClientChange::SameClient
        } else {
            ClientChange::NewClient
        };
        self.settings
            .execute(SettingsCommand::ChangeGoogleClient {
                client_id: Some(client_id),
            })
            .await?;
        self.settings
            .put_secret(&SecretSlot::GoogleClientSecret, client_secret)
            .await?;
        Ok(change)
    }

    /// Records a calendar connection event for `email`.
    pub(crate) async fn record_calendar_event(
        &self,
        email: &str,
        event: &SourceConnectionEvent,
    ) -> Result<(), AccountsError> {
        let key = ConnectionKey {
            kind: SourceKind::GoogleCalendar,
            account: email.to_owned(),
        };
        lifefs_source_sdk::record(&self.store, &key, event).await?;
        Ok(())
    }
}

/// The secret slot that holds a grant's refresh token.
pub(crate) const fn token_slot(token: GrantToken, account: String) -> SecretSlot {
    match token {
        GrantToken::Account => SecretSlot::GoogleRefreshToken { account },
        GrantToken::SplitDrive => SecretSlot::DriveRefreshToken { account },
    }
}
