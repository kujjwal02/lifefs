//! The OAuth client: storing it, and revoking the tokens the old client's grants held when the
//! client id changes. Every client change runs through `change_client`, so the app's route and
//! `lifefs secrets set google.client_id` revoke alike.

use lifefs_google_oauth::OAuthClient;
use lifefs_settings::{SecretSlot, SecretValue, SettingsCommand};
use lifefs_store::google_accounts::SealedGoogleToken;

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
    NewClient {
        revoke: RevokeOutcome,
        dropped_token_count: usize,
    },
}

impl GoogleAccounts {
    /// Stores the OAuth client id and secret. See [`Self::set_oauth_client_id`] for what a new
    /// id drops and revokes.
    ///
    /// # Errors
    /// As [`Self::set_oauth_client_id`].
    pub async fn set_oauth_client(
        &self,
        client_id: String,
        client_secret: &SecretValue,
    ) -> Result<ClientChange, AccountsError> {
        self.change_client(client_id, Some(client_secret)).await
    }

    /// Stores the OAuth client id alone; its secret follows in another call.
    /// `SettingsCommand::ChangeGoogleClient` validates the id (it must end in
    /// `.apps.googleusercontent.com`) and, for another id, drops the old secret and every
    /// refresh token; the store drops each token's grant with it. After that write commits, the
    /// dropped tokens are revoked at Google.
    ///
    /// # Errors
    /// [`AccountsError::Settings`]: `Invalid` naming `google.client_id`, or a storage failure.
    pub async fn set_oauth_client_id(
        &self,
        client_id: String,
    ) -> Result<ClientChange, AccountsError> {
        self.change_client(client_id, None).await
    }

    async fn change_client(
        &self,
        client_id: String,
        client_secret: Option<&SecretValue>,
    ) -> Result<ClientChange, AccountsError> {
        let current = self.settings.settings().await?.google.client_id;
        let is_same_client = current.as_deref() == Some(client_id.as_str());
        let (issuer, dropped_tokens) = if is_same_client {
            (None, Vec::new())
        } else {
            // The change drops the old secret, and an id set alone has no new secret yet, so the
            // client that issued the tokens is read before the write. Any failure to read it
            // leaves the revoke to the client stored after the write.
            (
                self.oauth_client().await.ok(),
                self.store.sealed_google_tokens().await?,
            )
        };
        self.settings
            .execute(SettingsCommand::ChangeGoogleClient {
                client_id: Some(client_id),
            })
            .await?;
        if let Some(client_secret) = client_secret {
            self.settings
                .put_secret(&SecretSlot::GoogleClientSecret, client_secret)
                .await?;
        }
        if is_same_client {
            return Ok(ClientChange::SameClient);
        }
        self.revoke_dropped(issuer, &dropped_tokens).await
    }

    async fn revoke_dropped(
        &self,
        issuer: Option<OAuthClient>,
        dropped_tokens: &[SealedGoogleToken],
    ) -> Result<ClientChange, AccountsError> {
        let revoke = self.revoke_tokens_with(issuer, dropped_tokens).await?;
        tracing::info!(
            google.token_count = dropped_tokens.len(),
            "a new Google OAuth client dropped the old client's refresh tokens"
        );
        Ok(ClientChange::NewClient {
            revoke,
            dropped_token_count: dropped_tokens.len(),
        })
    }
}
