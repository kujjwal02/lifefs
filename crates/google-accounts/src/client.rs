//! The OAuth client: storing it, and revoking the tokens the old client's grants held when the
//! client id changes.

use lifefs_settings::{SecretSlot, SecretValue, SettingsCommand};

use crate::AccountsError;
use crate::revoke::RevokeOutcome;
use crate::service::GoogleAccounts;

/// What storing an OAuth client did to the signed-in accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientChange {
    /// The same client id: only its secret was stored again, and every grant stays.
    SameClient,
    /// Another client id: every refresh token was dropped with its grant, because Google issued
    /// them to the old client, then revoked at Google. The accounts, their switches and the
    /// Drive copy stay; each account needs a sign-in again.
    NewClient { revoke: RevokeOutcome },
}

impl GoogleAccounts {
    /// Stores the OAuth client. `SettingsCommand::ChangeGoogleClient` validates the id (it must
    /// end in `.apps.googleusercontent.com`) and, for another id, drops the old secret and every
    /// refresh token; the store drops each token's grant with it. Then the secret is sealed,
    /// and the dropped tokens are revoked: Google's revoke needs no client credentials.
    ///
    /// # Errors
    /// [`AccountsError::Settings`]: `Invalid` naming `google.client_id`, or a storage failure.
    pub async fn set_oauth_client(
        &self,
        client_id: String,
        client_secret: &SecretValue,
    ) -> Result<ClientChange, AccountsError> {
        let current = self.settings.settings().await?.google.client_id;
        let is_same_client = current.as_deref() == Some(client_id.as_str());
        let dropped_tokens = if is_same_client {
            Vec::new()
        } else {
            self.store.sealed_google_tokens().await?
        };
        self.settings
            .execute(SettingsCommand::ChangeGoogleClient {
                client_id: Some(client_id),
            })
            .await?;
        self.settings
            .put_secret(&SecretSlot::GoogleClientSecret, client_secret)
            .await?;
        if is_same_client {
            return Ok(ClientChange::SameClient);
        }
        let revoke = self.revoke_tokens(&dropped_tokens).await?;
        tracing::info!(
            google.token_count = dropped_tokens.len(),
            "a new Google OAuth client dropped the old client's refresh tokens"
        );
        Ok(ClientChange::NewClient { revoke })
    }
}
