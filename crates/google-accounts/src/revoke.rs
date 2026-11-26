//! Revoking deleted refresh tokens at Google, after the delete commits: a token is gone from
//! lifefs whatever Google answers, and a failed revoke is reported so the owner can finish it.

use lifefs_google_oauth::{OAuthClient, Revocation, RevokeError};
use lifefs_settings::SecretValue;
use lifefs_store::google_accounts::SealedGoogleToken;

use crate::AccountsError;
use crate::service::{GoogleAccounts, token_slot};

/// How the revoke at Google went for a set of deleted tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RevokeOutcome {
    /// No refresh token was stored.
    NoToken,
    /// Google no longer knew any token.
    AlreadyInvalid,
    /// No OAuth client is stored, so nothing could ask Google. The token is deleted here; the
    /// owner can revoke it at myaccount.google.com/connections.
    ClientNotSet,
    /// Google could not be reached, or refused a revoke. The token is deleted here; the owner
    /// can revoke it at myaccount.google.com/connections.
    GoogleFailed,
    /// Google ended the grant. One revoke ends every token of the account's grant to this
    /// client, so this outranks a failure on another token of it.
    Revoked,
}

impl GoogleAccounts {
    /// Revokes each of `tokens` at Google with the stored OAuth client, and returns the
    /// highest-ranked outcome: `Revoked` over `GoogleFailed` over `AlreadyInvalid`.
    ///
    /// # Errors
    /// [`AccountsError::Settings`] when a token does not open, or [`AccountsError::Client`].
    pub(crate) async fn revoke_tokens(
        &self,
        tokens: &[SealedGoogleToken],
    ) -> Result<RevokeOutcome, AccountsError> {
        self.revoke_tokens_with(None, tokens).await
    }

    /// As [`Self::revoke_tokens`], with `issuer`, the client the tokens were issued to, when
    /// the caller read it before a write that dropped it. Absent: the stored client.
    ///
    /// # Errors
    /// As [`Self::revoke_tokens`].
    pub(crate) async fn revoke_tokens_with(
        &self,
        issuer: Option<OAuthClient>,
        tokens: &[SealedGoogleToken],
    ) -> Result<RevokeOutcome, AccountsError> {
        if tokens.is_empty() {
            return Ok(RevokeOutcome::NoToken);
        }
        let client = match issuer {
            Some(client) => client,
            None => match self.oauth_client().await {
                Ok(client) => client,
                Err(AccountsError::ClientNotSet) => return Ok(RevokeOutcome::ClientNotSet),
                Err(error) => return Err(error),
            },
        };
        let opened = tokens
            .iter()
            .map(|stored| {
                let slot = token_slot(stored.token, stored.subject.clone());
                self.settings.open(&slot, &stored.sealed)
            })
            .collect::<Result<Vec<SecretValue>, _>>()?;
        let mut outcome = RevokeOutcome::NoToken;
        for token in opened {
            let revoked = match client.revoke(token.expose()).await {
                Ok(Revocation::Revoked) => RevokeOutcome::Revoked,
                Ok(Revocation::AlreadyInvalid) => RevokeOutcome::AlreadyInvalid,
                Err(error) => {
                    log_revoke_failed(error);
                    RevokeOutcome::GoogleFailed
                }
            };
            outcome = outcome.max(revoked);
        }
        Ok(outcome)
    }
}

fn log_revoke_failed(error: RevokeError) {
    tracing::warn!(
        error.kind = error.kind(),
        "a deleted Google refresh token was not revoked at Google"
    );
}
