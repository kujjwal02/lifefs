//! Every change to the Google accounts: a finished sign-in, a use switch, the match order, a
//! removal, and the recordings keeper.

use jiff::Timestamp;
use lifefs_core::{GoogleUse, RecordingsKeeper, SourceConnectionEvent, UseSwitch};
use lifefs_settings::{SecretSlot, SecretValue};
use lifefs_source_google_calendar::scopes::CALENDAR_EVENTS_READONLY;
use lifefs_source_google_calendar::{GoogleGrant, Revocation, RevokeError, SignedIn};
use lifefs_store::google_accounts::{AccountArrival, MatchOrderWrite, SignInRecord, SignInWrite};

use crate::AccountsError;
use crate::service::{GoogleAccounts, token_slot};
use crate::uses::{KEEPER_SCOPE, grant_of, grant_problem, holds_scope, required_scopes, use_of};

/// A stored sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAccount {
    /// The stored spelling of the address.
    pub email: String,
    pub granted_scopes: Vec<String>,
    pub arrival: AccountArrival,
}

/// What a sign-in must ask to fix a use or the keeper: its scope group, on Google's account
/// chooser preset to the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInNeeded {
    pub email: String,
    pub grant: GoogleGrant,
}

/// The outcome of a change that names one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountChange {
    Changed,
    /// The stored grants lack a scope the change needs. Nothing changed.
    NeedsSignIn(SignInNeeded),
    /// No account has the address.
    UnknownAccount,
}

/// How the revoke at Google went for a removed account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    Revoked,
    /// Google no longer knew the token.
    AlreadyInvalid,
    /// No refresh token was stored.
    NoToken,
    /// No OAuth client is stored, so nothing could ask Google. The token is deleted here; the
    /// owner can revoke it at myaccount.google.com/connections.
    ClientNotSet,
    /// Google could not be reached, or refused the revoke. The token is deleted here; the owner
    /// can revoke it at myaccount.google.com/connections.
    GoogleFailed,
}

/// A removed account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub revoke: RevokeOutcome,
    /// The keeper after the removal: `NoAccount` when the removed account kept recordings.
    pub keeper: RecordingsKeeper,
}

impl GoogleAccounts {
    /// Stores a finished sign-in that asked `asked`, with the OAuth client `client_id` it ran
    /// with: the sealed token, the grant and the asked uses switched on, in one transaction.
    /// The same address signed in again refreshes its account. A use whose scope the owner
    /// unticked is on and reports a missing scope. A sign-in never chooses the recordings
    /// keeper: the owner does.
    ///
    /// # Errors
    /// [`AccountsError::ClientChanged`] when the stored client is no longer `client_id`;
    /// [`AccountsError::Store`] or [`AccountsError::Settings`].
    pub async fn record_sign_in(
        &self,
        signed_in: SignedIn,
        asked: &[GoogleGrant],
        client_id: &str,
    ) -> Result<RecordedAccount, AccountsError> {
        let SignedIn {
            account,
            refresh_token,
            granted_scopes,
        } = signed_in;
        let email = match self.store.google_account(&account).await? {
            Some(stored) => stored.email,
            None => account,
        };
        let slot = SecretSlot::GoogleRefreshToken {
            account: email.clone(),
        };
        let sealed_token = self
            .settings
            .seal(&slot, &SecretValue::new(refresh_token))?;
        let turn_on: Vec<GoogleUse> = asked.iter().copied().map(use_of).collect();
        let written = self
            .store
            .record_google_sign_in(SignInRecord {
                email: &email,
                scopes: &granted_scopes,
                sealed_token: &sealed_token,
                client_id,
                turn_on: &turn_on,
            })
            .await?;
        let (arrival, switched_on) = match written {
            SignInWrite::Recorded {
                arrival,
                switched_on,
            } => (arrival, switched_on),
            SignInWrite::ClientChanged => return Err(AccountsError::ClientChanged),
        };
        let at = Timestamp::now();
        // A calendar the owner switched off was paused; the sign-in switched it on again.
        if switched_on.contains(&GoogleUse::Calendar) {
            let resume = SourceConnectionEvent::ResumeRequested { at };
            self.record_calendar_event(&email, &resume).await?;
        }
        let holds = |scope: &str| granted_scopes.iter().any(|held| held == scope);
        let authorized = SourceConnectionEvent::Authorized { at };
        if holds(CALENDAR_EVENTS_READONLY) {
            self.record_calendar_event(&email, &authorized).await?;
        }
        if holds(KEEPER_SCOPE) {
            self.store
                .apply_google_drive_event(&email, &authorized)
                .await?;
        }
        Ok(RecordedAccount {
            email,
            granted_scopes,
            arrival,
        })
    }

    /// Switches one use. Turning a use on whose scopes the grants lack changes nothing and
    /// names the sign-in that adds them. Calendar off pauses its connection; on resumes it.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn set_use(
        &self,
        email: &str,
        google_use: GoogleUse,
        switch: UseSwitch,
    ) -> Result<AccountChange, AccountsError> {
        let Some(account) = self.store.google_account(email).await? else {
            return Ok(AccountChange::UnknownAccount);
        };
        let lacks_scope = grant_problem(&account, required_scopes(google_use)).is_some();
        if switch == UseSwitch::On && lacks_scope {
            return Ok(AccountChange::NeedsSignIn(SignInNeeded {
                email: account.email,
                grant: grant_of(google_use),
            }));
        }
        if !self
            .store
            .set_google_use(&account.email, google_use, switch)
            .await?
        {
            return Ok(AccountChange::UnknownAccount);
        }
        if google_use == GoogleUse::Calendar {
            let at = Timestamp::now();
            let event = match switch {
                UseSwitch::On => SourceConnectionEvent::ResumeRequested { at },
                UseSwitch::Off => SourceConnectionEvent::PauseRequested { at },
            };
            self.record_calendar_event(&account.email, &event).await?;
        }
        Ok(AccountChange::Changed)
    }

    /// Sets the calendar match order. `emails` must name every account once.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn set_match_order(
        &self,
        emails: &[String],
    ) -> Result<MatchOrderWrite, AccountsError> {
        Ok(self.store.set_google_match_order(emails).await?)
    }

    /// Revokes the account's tokens at Google, then removes it with its grants, secrets and
    /// connections. Its pulls stop; the observations it brought in stay. A removed keeper leaves
    /// no account keeping recordings, and the archive turns off.
    ///
    /// # Errors
    /// [`AccountsError::Store`] or [`AccountsError::Settings`]. `Ok(None)` for an unknown address.
    pub async fn remove(&self, email: &str) -> Result<Option<Removal>, AccountsError> {
        let Some(account) = self.store.google_account(email).await? else {
            return Ok(None);
        };
        let revoke = self.revoke_grants(&account).await?;
        if self
            .store
            .remove_google_account(&account.email)
            .await?
            .is_none()
        {
            return Ok(None);
        }
        let keeper = self.store.recordings_keeper().await?;
        Ok(Some(Removal { revoke, keeper }))
    }

    /// Revokes each stored token of `account` at Google. Google ends the whole grant at the
    /// first revoke, so a later token of the same account may answer as already invalid.
    async fn revoke_grants(
        &self,
        account: &lifefs_store::google_accounts::GoogleAccount,
    ) -> Result<RevokeOutcome, AccountsError> {
        let mut tokens = Vec::new();
        for grant in &account.grants {
            let slot = token_slot(grant.token, account.email.clone());
            if let Some(token) = self.settings.secret(&slot).await? {
                tokens.push(token);
            }
        }
        if tokens.is_empty() {
            return Ok(RevokeOutcome::NoToken);
        }
        let client = match self.oauth_client().await {
            Ok(client) => client,
            Err(AccountsError::ClientNotSet) => return Ok(RevokeOutcome::ClientNotSet),
            Err(error) => return Err(error),
        };
        let mut revoke = RevokeOutcome::GoogleFailed;
        for token in tokens {
            let outcome = match client.revoke(token.expose()).await {
                Ok(Revocation::Revoked) => RevokeOutcome::Revoked,
                Ok(Revocation::AlreadyInvalid) => RevokeOutcome::AlreadyInvalid,
                Err(error) => {
                    log_revoke_failed(error);
                    RevokeOutcome::GoogleFailed
                }
            };
            if revoke != RevokeOutcome::Revoked {
                revoke = outcome;
            }
        }
        Ok(revoke)
    }

    /// Chooses the account that keeps new recordings, or none. The account must hold
    /// `drive.file`. Old copies stay where they are. No account turns the archive off. Choosing an
    /// account leaves `media.archive_enabled` as it is.
    ///
    /// # Errors
    /// [`AccountsError::Store`] or [`AccountsError::Settings`].
    pub async fn set_recordings_keeper(
        &self,
        keeper: &RecordingsKeeper,
    ) -> Result<AccountChange, AccountsError> {
        let chosen = match keeper {
            RecordingsKeeper::NoAccount => RecordingsKeeper::NoAccount,
            RecordingsKeeper::Account(email) => {
                let Some(account) = self.store.google_account(email).await? else {
                    return Ok(AccountChange::UnknownAccount);
                };
                if !holds_scope(&account, KEEPER_SCOPE) {
                    return Ok(AccountChange::NeedsSignIn(SignInNeeded {
                        email: account.email,
                        grant: GoogleGrant::Drive,
                    }));
                }
                RecordingsKeeper::Account(account.email)
            }
        };
        if !self.store.set_recordings_keeper(&chosen).await? {
            return Ok(AccountChange::UnknownAccount);
        }
        Ok(AccountChange::Changed)
    }
}

fn log_revoke_failed(error: RevokeError) {
    tracing::warn!(
        error.kind = error.kind(),
        "a removed Google account's token was not revoked at Google"
    );
}
