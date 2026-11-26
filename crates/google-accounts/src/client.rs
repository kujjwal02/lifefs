//! The OAuth client: storing it, and when the client id changes, revoking the tokens the old
//! client's grants held. Every client change runs through `change_client`, so the app's route
//! and `lifefs secrets set google.client_id` drop, notify and revoke alike, and no caller can
//! skip a step.

use std::collections::BTreeSet;

use lifefs_settings::{SecretValue, SettingsCommand};
use lifefs_store::google_accounts::GrantSharing;

use crate::AccountsError;
use crate::revoke::RevokeOutcome;
use crate::service::GoogleAccounts;

/// What storing an OAuth client did. The write has committed in every case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientWrite {
    /// The same client id: only its secret was stored again, and every grant stays.
    SameClient,
    /// No client id was stored before: nothing was dropped.
    FirstClient,
    /// Another client id: every refresh token was dropped with its grant, because Google issued
    /// them to the old client, and each grant meeting-capture does not share was revoked. The
    /// accounts, their switches and the Drive copy stay; each account needs a sign-in again.
    NewClient(ClientChangeRevoke),
}

/// How the revoke of a client change's dropped tokens went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientChangeRevoke {
    /// The worst outcome across the accounts whose grant was revoked. `NoToken` when none was.
    pub revoke: RevokeOutcome,
    /// The accounts whose grant may still be valid at Google, for the owner to finish by hand.
    pub unrevoked_accounts: Vec<String>,
    pub dropped_token_count: usize,
    /// The accounts whose grant meeting-capture shares under the old client: dropped here and
    /// left at Google, because a revoke would end meeting-capture's access.
    pub left_at_google_count: usize,
}

impl GoogleAccounts {
    /// Stores the OAuth client id and secret in one settings write. See
    /// [`Self::set_oauth_client_id`] for what a new id does.
    ///
    /// # Errors
    /// As [`Self::set_oauth_client_id`].
    pub async fn set_oauth_client(
        &self,
        client_id: String,
        client_secret: &SecretValue,
    ) -> Result<ClientWrite, AccountsError> {
        self.change_client(client_id, Some(client_secret.clone()))
            .await
    }

    /// Stores the OAuth client id alone; its secret follows in another call.
    /// `SettingsCommand::ChangeGoogleClient` validates the id (it must end in
    /// `.apps.googleusercontent.com`) and, for another id, drops the old secret and every
    /// refresh token in its revision-checked write; the store drops each token's grant with it.
    /// Once the write commits, every subscriber of [`Self::subscribe_client_changes`] hears of
    /// it, then each dropped grant meeting-capture does not share is revoked at Google.
    ///
    /// # Errors
    /// [`AccountsError::Settings`]: `Invalid` naming `google.client_id`, a seal or a storage
    /// failure. Nothing was written then. No error follows the commit: a failed revoke is an
    /// outcome in the reply.
    pub async fn set_oauth_client_id(
        &self,
        client_id: String,
    ) -> Result<ClientWrite, AccountsError> {
        self.change_client(client_id, None).await
    }

    async fn change_client(
        &self,
        client_id: String,
        client_secret: Option<SecretValue>,
    ) -> Result<ClientWrite, AccountsError> {
        let executed = self
            .settings
            .execute(SettingsCommand::ChangeGoogleClient {
                client_id: Some(client_id),
                client_secret,
            })
            .await?;
        if executed.dropped_kinds.is_empty() {
            return Ok(match executed.replaced.google.client_id {
                Some(_) => ClientWrite::SameClient,
                None => ClientWrite::FirstClient,
            });
        }
        tracing::info!(
            google.token_count = executed.dropped_secrets.len(),
            "a new Google OAuth client dropped the old client's refresh tokens"
        );
        // Every token is gone: a waiting sign-in on the old client and every cached Drive access
        // token stop before the revoke's round trips to Google.
        self.client_changes.send_replace(());
        let dropped_token_count = executed.dropped_secrets.len();
        let (shared, revoked): (Vec<_>, Vec<_>) =
            executed
                .dropped_secrets
                .into_iter()
                .partition(|token| match token.sharing {
                    GrantSharing::SharedWithMeetingCapture => true,
                    GrantSharing::NotShared => false,
                });
        let left_at_google: BTreeSet<String> = shared
            .iter()
            .map(|token| token.subject.to_lowercase())
            .collect();
        let report = self.revoker.revoke(revoked).await;
        Ok(ClientWrite::NewClient(ClientChangeRevoke {
            revoke: report.outcome,
            unrevoked_accounts: report.unrevoked_accounts,
            dropped_token_count,
            left_at_google_count: left_at_google.len(),
        }))
    }
}
