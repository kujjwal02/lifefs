//! Revoking deleted refresh tokens at Google, after the delete commits: a token is gone from
//! lifefs whatever Google answers, and a failed revoke is reported so the owner can finish it.
//! Nothing here fails the change that deleted the tokens: each failure is an outcome.

use std::collections::BTreeMap;
use std::sync::Arc;

use lifefs_google_oauth::{Revocation, RevokeEndpoint, RevokeError};
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use lifefs_store::google_accounts::SealedGoogleToken;

use crate::service::token_slot;

/// How the revoke at Google went for a set of deleted tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// No grant was revoked: no token was stored, or each grant was left at Google.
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

    /// Whether the owner must finish the revoke by hand.
    const fn is_unfinished(self) -> bool {
        match self {
            Self::NoToken | Self::AlreadyInvalid | Self::Revoked => false,
            Self::Unreadable | Self::GoogleFailed => true,
        }
    }
}

/// How the revoke of a set of deleted tokens went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RevokeReport {
    /// The worst account's outcome (see [`RevokeOutcome::report_rank`]).
    pub(crate) outcome: RevokeOutcome,
    /// The accounts whose grant may still be valid at Google, `Unreadable` or `GoogleFailed`,
    /// each in the spelling its seal binds. The owner removes lifefs for each at
    /// myaccount.google.com/connections.
    pub(crate) unrevoked_accounts: Vec<String>,
}

/// Revokes deleted refresh tokens at Google. Cheap to clone, so a revoke runs in a task of its own.
#[derive(Clone)]
pub(crate) struct TokenRevoker {
    pub(crate) settings: Arc<SettingsService<Store>>,
    pub(crate) endpoint: RevokeEndpoint,
}

impl TokenRevoker {
    /// Revokes each of `tokens` at Google in a task of its own, so a caller that stops waiting,
    /// such as a request the app closed, stops no revoke. Within one account the best token
    /// outcome counts (see [`RevokeOutcome::grant_rank`]); across accounts the worst one. Every
    /// token is tried, and a token that fails stops no other.
    pub(crate) async fn revoke(&self, tokens: Vec<SealedGoogleToken>) -> RevokeReport {
        let mut accounts: Vec<String> =
            tokens.iter().map(|stored| stored.subject.clone()).collect();
        accounts.sort_by_key(|subject| subject.to_lowercase());
        accounts.dedup_by_key(|subject| subject.to_lowercase());
        let task_revoker = self.clone();
        let finished = tokio::spawn(async move { task_revoker.revoke_all(&tokens).await }).await;
        finished.unwrap_or_else(|_| {
            tracing::warn!(
                error.kind = "google_revoke.task_failed",
                "the revoke of deleted Google refresh tokens stopped before it finished"
            );
            RevokeReport {
                outcome: RevokeOutcome::GoogleFailed,
                unrevoked_accounts: accounts,
            }
        })
    }

    async fn revoke_all(&self, tokens: &[SealedGoogleToken]) -> RevokeReport {
        // Google treats an address case-insensitively, so two spellings are one account.
        let mut by_account = BTreeMap::<String, (String, RevokeOutcome)>::new();
        for stored in tokens {
            let revoked = self.revoke_token(stored).await;
            by_account
                .entry(stored.subject.to_lowercase())
                .and_modify(|(_, account)| {
                    if revoked.grant_rank() > account.grant_rank() {
                        *account = revoked;
                    }
                })
                .or_insert_with(|| (stored.subject.clone(), revoked));
        }
        let outcome = by_account
            .values()
            .map(|(_, account)| *account)
            .max_by_key(|account| account.report_rank())
            .unwrap_or(RevokeOutcome::NoToken);
        let unrevoked_accounts = by_account
            .into_values()
            .filter(|(_, account)| account.is_unfinished())
            .map(|(subject, _)| subject)
            .collect();
        RevokeReport {
            outcome,
            unrevoked_accounts,
        }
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
        match self.endpoint.revoke(token.expose()).await {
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
