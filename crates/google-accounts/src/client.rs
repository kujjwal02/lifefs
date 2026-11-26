//! The OAuth client: storing it, and revoking the tokens the old client's grants held when the
//! client id changes. Every client change runs through `change_client`, so the app's route and
//! `lifefs secrets set google.client_id` drop and revoke alike.

use lifefs_core::TokenOrigin;
use lifefs_settings::{SecretValue, SettingsCommand};
use lifefs_store::google_accounts::SealedGoogleToken;

use crate::AccountsError;
use crate::revoke::RevokeOutcome;
use crate::service::GoogleAccounts;

/// What storing an OAuth client wrote. The write has committed either way.
#[derive(Debug)]
pub enum ClientWrite {
    /// The same client id: only its secret was stored again, and every grant stays.
    SameClient,
    /// Another client id: every refresh token was dropped with its grant, because Google issued
    /// them to the old client. The accounts, their switches and the Drive copy stay; each
    /// account needs a sign-in again. The caller stops what used the old grants, then passes
    /// the tokens to [`GoogleAccounts::revoke_dropped`].
    NewClient(DroppedTokens),
}

/// The refresh tokens a client change deleted, read by the delete itself.
#[derive(Debug)]
#[must_use = "pass the dropped tokens to GoogleAccounts::revoke_dropped"]
pub struct DroppedTokens {
    tokens: Vec<SealedGoogleToken>,
}

/// How the revoke of a client change's dropped tokens went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DroppedTokensRevoke {
    /// The worst outcome across the accounts whose signed-in tokens were revoked. `NoToken`
    /// when none was.
    pub revoke: RevokeOutcome,
    pub dropped_token_count: usize,
    /// Tokens `lifefs import mc` stored: dropped here and left at Google, because
    /// meeting-capture holds the same grant and a revoke would end its access.
    pub left_at_google_count: usize,
}

impl GoogleAccounts {
    /// Stores the OAuth client id and secret in one settings write. See
    /// [`Self::set_oauth_client_id`] for what a new id drops.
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
    ///
    /// # Errors
    /// [`AccountsError::Settings`]: `Invalid` naming `google.client_id`, a seal or a storage
    /// failure. Nothing was written then.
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
            return Ok(ClientWrite::SameClient);
        }
        tracing::info!(
            google.token_count = executed.dropped_secrets.len(),
            "a new Google OAuth client dropped the old client's refresh tokens"
        );
        Ok(ClientWrite::NewClient(DroppedTokens {
            tokens: executed.dropped_secrets,
        }))
    }

    /// Revokes the signed-in tokens a client change dropped, at Google, and leaves the imported
    /// ones there. Never fails: the change has committed, and each failure is an outcome.
    pub async fn revoke_dropped(&self, dropped: DroppedTokens) -> DroppedTokensRevoke {
        let dropped_token_count = dropped.tokens.len();
        let (imported, signed_in): (Vec<_>, Vec<_>) =
            dropped
                .tokens
                .into_iter()
                .partition(|token| match token.origin {
                    TokenOrigin::Imported => true,
                    TokenOrigin::SignedIn => false,
                });
        DroppedTokensRevoke {
            revoke: self.revoke_tokens(&signed_in).await,
            dropped_token_count,
            left_at_google_count: imported.len(),
        }
    }
}
