//! Revoking deleted refresh tokens at Google, after the delete commits: a token is gone from
//! lifefs whatever Google answers, and a failed revoke is reported so the owner can finish it.
//! Nothing here fails the change that deleted the tokens: each failure is an outcome.

use std::collections::BTreeMap;

use lifefs_google_oauth::{Revocation, RevokeError};
use lifefs_store::google_accounts::SealedGoogleToken;

use crate::service::{GoogleAccounts, token_slot};

/// How the revoke at Google went for a set of deleted tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// No refresh token was revoked: none was stored, or each was left at Google.
    NoToken,
    /// Google no longer knew any token.
    AlreadyInvalid,
    /// A token did not open with this key file, so nothing could ask Google. The token is
    /// deleted here; the owner can revoke it at myaccount.google.com/connections.
    Unreadable,
    /// Google could not be reached, or refused a revoke. The token is deleted here; the owner
    /// can revoke it at myaccount.google.com/connections.
    GoogleFailed,
    /// Google ended the grant.
    Revoked,
}

impl RevokeOutcome {
    /// The rank among the tokens of one account. Its tokens hold one grant to the client, and
    /// one revoke ends every token of it, so `Revoked` outranks a failure on another token.
    const fn grant_rank(self) -> u8 {
        match self {
            Self::NoToken => 0,
            Self::AlreadyInvalid => 1,
            Self::Unreadable => 2,
            Self::GoogleFailed => 3,
            Self::Revoked => 4,
        }
    }

    /// The rank across accounts: an account the owner must finish by hand outranks every
    /// account Google settled, so one revoked account never hides a failed one.
    const fn report_rank(self) -> u8 {
        match self {
            Self::NoToken => 0,
            Self::AlreadyInvalid => 1,
            Self::Revoked => 2,
            Self::GoogleFailed => 3,
            Self::Unreadable => 4,
        }
    }
}

impl GoogleAccounts {
    /// Revokes each of `tokens` at Google and returns the worst account's outcome. Within one
    /// account the best token outcome counts (see [`RevokeOutcome::grant_rank`]); across
    /// accounts the worst one (see [`RevokeOutcome::report_rank`]). Every token is tried, and
    /// a token that fails stops no other.
    pub(crate) async fn revoke_tokens(&self, tokens: &[SealedGoogleToken]) -> RevokeOutcome {
        // Google treats an address case-insensitively, so two spellings are one account.
        let mut by_account = BTreeMap::<String, RevokeOutcome>::new();
        for stored in tokens {
            let revoked = self.revoke_token(stored).await;
            by_account
                .entry(stored.subject.to_lowercase())
                .and_modify(|account| {
                    if revoked.grant_rank() > account.grant_rank() {
                        *account = revoked;
                    }
                })
                .or_insert(revoked);
        }
        by_account
            .into_values()
            .max_by_key(|account| account.report_rank())
            .unwrap_or(RevokeOutcome::NoToken)
    }

    async fn revoke_token(&self, stored: &SealedGoogleToken) -> RevokeOutcome {
        let slot = token_slot(stored.token, stored.subject.clone());
        let Ok(token) = self.settings.open(&slot, &stored.sealed) else {
            tracing::warn!(
                error.kind = "google_revoke.unreadable",
                "a deleted Google refresh token did not open, so it was not revoked at Google"
            );
            return RevokeOutcome::Unreadable;
        };
        match self.revoke_endpoint.revoke(token.expose()).await {
            Ok(Revocation::Revoked) => RevokeOutcome::Revoked,
            Ok(Revocation::AlreadyInvalid) => RevokeOutcome::AlreadyInvalid,
            Err(error) => {
                log_revoke_failed(error);
                RevokeOutcome::GoogleFailed
            }
        }
    }
}

fn log_revoke_failed(error: RevokeError) {
    tracing::warn!(
        error.kind = error.kind(),
        "a deleted Google refresh token was not revoked at Google"
    );
}
