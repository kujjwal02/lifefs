//! Every change to the Google accounts: a finished sign-in, a use switch, the match order, a
//! removal, and the Drive copy.

use jiff::Timestamp;
use lifefs_core::{DriveCopy, GoogleEmail, GoogleUse, UseSwitch};
use lifefs_google_oauth::scopes::CALENDAR_EVENTS_READONLY;
use lifefs_google_oauth::{GoogleGrant, SignedIn};
use lifefs_settings::{SecretSlot, SecretValue};
use lifefs_store::google_accounts::{
    AccountArrival, AuthorizedConnection, MatchOrderWrite, SignInRecord, SignInWrite, TokenSource,
};

use crate::AccountsError;
use crate::revoke::RevokeOutcome;
use crate::service::GoogleAccounts;
use crate::uses::{KEEPER_SCOPE, grant_of, grant_problem, holds_scope, required_scopes};

/// A stored sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAccount {
    /// The stored spelling of the address.
    pub email: GoogleEmail,
    pub granted_scopes: Vec<String>,
    pub arrival: AccountArrival,
}

/// What a sign-in asks Google to fix a change, and whether it switches a use on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInAsk {
    /// Ask the use's scopes and switch the use on.
    TurnOn(GoogleUse),
    /// Ask the scope group only. The Drive copy's keeper needs `drive.file`, and decision 107
    /// asks every Drive scope together, but keeping recordings is no reason to play them.
    ScopesOnly(GoogleGrant),
}

/// The sign-in a change needs, on Google's account chooser preset to the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInNeeded {
    pub email: GoogleEmail,
    pub ask: SignInAsk,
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

/// A removed account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub email: GoogleEmail,
    pub revoke: RevokeOutcome,
    /// The Drive copy after the removal: `Off` when the removed account was the keeper.
    pub drive_copy: DriveCopy,
}

impl GoogleAccounts {
    /// Stores a finished sign-in with the OAuth client `client_id` it ran with: the sealed
    /// token, the grant, the uses in `turn_on` switched on, and the connections its scopes
    /// serve marked signed in, in one transaction. The same address signed in again refreshes
    /// its account. A use whose scope the owner unticked is on and reports a missing scope. A
    /// sign-in never turns the Drive copy on: the owner does, in Storage. A `MeetingCapture`
    /// `source` records that meeting-capture shares the grant under `client_id`.
    ///
    /// # Errors
    /// [`AccountsError::ClientChanged`] when the stored client is no longer `client_id`;
    /// [`AccountsError::Store`] or [`AccountsError::Settings`].
    pub async fn record_sign_in(
        &self,
        signed_in: SignedIn,
        turn_on: &[GoogleUse],
        client_id: &str,
        source: TokenSource,
    ) -> Result<RecordedAccount, AccountsError> {
        let SignedIn {
            account,
            refresh_token,
            granted_scopes,
        } = signed_in;
        let google_email = GoogleEmail::parse(&account).map_err(|_| AccountsError::NotAnEmail)?;
        let email = match self.store.google_account(google_email.as_str()).await? {
            Some(stored) => stored.email,
            None => google_email,
        };
        let slot = SecretSlot::GoogleRefreshToken {
            account: email.as_str().to_owned(),
        };
        let sealed_token = self
            .settings
            .seal(&slot, &SecretValue::new(refresh_token))?;
        let holds = |scope: &str| granted_scopes.iter().any(|held| held == scope);
        let authorized: Vec<AuthorizedConnection> = [
            (CALENDAR_EVENTS_READONLY, AuthorizedConnection::Calendar),
            (KEEPER_SCOPE, AuthorizedConnection::Drive),
        ]
        .into_iter()
        .filter(|(scope, _)| holds(scope))
        .map(|(_, connection)| connection)
        .collect();
        let written = self
            .store
            .record_google_sign_in(SignInRecord {
                email: email.as_str(),
                scopes: &granted_scopes,
                sealed_token: &sealed_token,
                client_id,
                source,
                turn_on,
                authorized: &authorized,
                at: Timestamp::now(),
            })
            .await?;
        let arrival = match written {
            SignInWrite::Recorded { arrival, .. } => arrival,
            SignInWrite::ClientChanged => return Err(AccountsError::ClientChanged),
        };
        Ok(RecordedAccount {
            email,
            granted_scopes,
            arrival,
        })
    }

    /// Switches one use. Turning a use on whose scopes the grants lack changes nothing and
    /// names the sign-in that adds them. The store pauses or resumes the calendar connection in
    /// the switch's transaction.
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
                ask: SignInAsk::TurnOn(google_use),
            }));
        }
        let is_switched = self
            .store
            .set_google_use(account.email.as_str(), google_use, switch, Timestamp::now())
            .await?;
        Ok(if is_switched {
            AccountChange::Changed
        } else {
            AccountChange::UnknownAccount
        })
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

    /// Removes the account with its grants, secrets and connections in one transaction, then
    /// revokes the deleted tokens at Google, a grant meeting-capture shares included: the owner
    /// removed the account, and the Remove confirmation says so. Its pulls stop; the observations it brought in stay. Removing the keeper turns
    /// the Drive copy off in the same transaction.
    ///
    /// # Errors
    /// [`AccountsError::Store`] or [`AccountsError::Settings`]. `Ok(None)` for an unknown address.
    pub async fn remove(&self, email: &str) -> Result<Option<Removal>, AccountsError> {
        let Some(removed) = self.store.remove_google_account(email).await? else {
            return Ok(None);
        };
        let revoke = self.revoker.revoke(removed.tokens).await.outcome;
        let drive_copy = self.store.drive_copy().await?;
        Ok(Some(Removal {
            email: removed.email,
            revoke,
            drive_copy,
        }))
    }

    /// Turns the Drive copy off, or on to one account, which must hold `drive.file`. Copies
    /// made before stay where they are, and each record names its account.
    ///
    /// # Errors
    /// [`AccountsError::Store`].
    pub async fn set_drive_copy(&self, copy: &DriveCopy) -> Result<AccountChange, AccountsError> {
        let chosen = match copy {
            DriveCopy::Off => DriveCopy::Off,
            DriveCopy::On { keeper } => {
                let Some(account) = self.store.google_account(keeper.as_str()).await? else {
                    return Ok(AccountChange::UnknownAccount);
                };
                if !holds_scope(&account, KEEPER_SCOPE) {
                    return Ok(AccountChange::NeedsSignIn(SignInNeeded {
                        email: account.email,
                        ask: SignInAsk::ScopesOnly(GoogleGrant::Drive),
                    }));
                }
                DriveCopy::On {
                    keeper: account.email,
                }
            }
        };
        if !self.store.set_drive_copy(&chosen).await? {
            return Ok(AccountChange::UnknownAccount);
        }
        Ok(AccountChange::Changed)
    }
}

impl SignInAsk {
    /// The scope group the sign-in asks.
    #[must_use]
    pub const fn grant(self) -> GoogleGrant {
        match self {
            Self::TurnOn(google_use) => grant_of(google_use),
            Self::ScopesOnly(grant) => grant,
        }
    }
}
