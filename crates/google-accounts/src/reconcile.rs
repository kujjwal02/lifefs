//! Settles what older data left at the server's start: refresh tokens no account spells as its
//! own, and grants whose scopes the store migration assumed. Both need the secret key and the
//! OAuth client, which only this crate holds, so the migration could not do it.

use std::sync::Arc;

use lifefs_core::GrantScopes;
use lifefs_store::google_accounts::{StrayHome, StrayToken};

use crate::AccountsError;
use crate::service::{GoogleAccounts, token_slot};

/// What one reconcile did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GrantsReconciled {
    /// Stray tokens given an account.
    pub tokens_adopted: usize,
    /// Assumed grants whose scopes Google listed and the store now holds.
    pub grants_checked: usize,
}

impl GoogleAccounts {
    /// [`Self::reconcile_grants`] for the server's start, in its own task: a failure is logged
    /// and the next start tries again, since nothing waits on it.
    pub async fn reconcile_at_start(self: Arc<Self>) {
        match self.reconcile_grants().await {
            Ok(reconciled) => log_reconciled(reconciled),
            Err(error) => log_unreconciled(error.kind()),
        }
    }

    /// Gives each stray token an account, then asks Google once for the scopes of each assumed
    /// grant. A token stored under another case of an account's address is sealed again for
    /// the account's spelling; one with no account gets a new account with both uses off, so
    /// the owner sees it and can remove it with a revoke. A reply that lists no scopes, or a
    /// refresh that fails, keeps the assumed scopes, and the next start asks again.
    ///
    /// # Errors
    /// [`AccountsError::Store`] or [`AccountsError::Settings`].
    pub async fn reconcile_grants(&self) -> Result<GrantsReconciled, AccountsError> {
        let mut reconciled = GrantsReconciled::default();
        for stray in self.store.stray_google_tokens().await? {
            let home = self.stray_home(&stray)?;
            self.store.adopt_stray_google_token(&stray, &home).await?;
            reconciled.tokens_adopted += 1;
        }
        let client = match self.oauth_client().await {
            Ok(client) => client,
            Err(AccountsError::ClientNotSet) => return Ok(reconciled),
            Err(error) => return Err(error),
        };
        for account in self.store.google_accounts().await? {
            let assumed = account
                .grants
                .iter()
                .filter(|grant| grant.scopes_from == GrantScopes::Assumed);
            for grant in assumed {
                let slot = token_slot(grant.token, account.email.as_str().to_owned());
                let Some(token) = self.settings.secret(&slot).await? else {
                    continue;
                };
                match client.granted_scopes(token.expose()).await {
                    Ok(Some(scopes)) => {
                        self.store
                            .record_assumed_grant_scopes(&account.email, grant.token, &scopes)
                            .await?;
                        reconciled.grants_checked += 1;
                    }
                    Ok(None) => {}
                    Err(error) => log_check_failed(error.kind()),
                }
            }
        }
        Ok(reconciled)
    }

    fn stray_home(&self, stray: &StrayToken) -> Result<StrayHome, AccountsError> {
        let Some(account) = &stray.account else {
            return Ok(StrayHome::NewAccount);
        };
        let token = self.settings.open(
            &token_slot(stray.token, stray.subject.clone()),
            &stray.sealed,
        )?;
        let sealed = self.settings.seal(
            &token_slot(stray.token, account.as_str().to_owned()),
            &token,
        )?;
        Ok(StrayHome::Resealed {
            account: account.clone(),
            sealed,
        })
    }
}

fn log_check_failed(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "Google did not list the scopes of an assumed grant; the assumed scopes stay"
    );
}

fn log_reconciled(reconciled: GrantsReconciled) {
    tracing::info!(
        google.token_count = reconciled.tokens_adopted,
        google.grant_count = reconciled.grants_checked,
        "the Google grants from older data were settled"
    );
}

fn log_unreconciled(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "the Google grants from older data were not settled; the next start tries again"
    );
}
