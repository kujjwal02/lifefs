//! Removing a Google account: its rows, its tokens handed back for the revoke, and the record
//! that meeting-capture shares its grant, in one transaction.

use lifefs_core::{ClosedSet as _, SourceKind};
use lifefs_settings::SealedSecret;

use super::{GrantSharing, RemovedAccount, SealedGoogleToken, grants, stored_email};
use crate::{Result, Store};

impl Store {
    /// Removes the account, its grants and their secrets, its Drive connection, its calendar
    /// connection, the record that meeting-capture shares its grant, and the Drive copy when it
    /// was the keeper, in one transaction. The Drive copy then turns off: its row goes with the
    /// account. Observations it brought in stay. The sealed tokens come back from the delete
    /// itself, so a token a sign-in stored before the commit is in the reply and none stored
    /// after is lost. Secrets are matched on the address in any case. The caller revokes the
    /// tokens, which ends a grant meeting-capture shares too, so its record goes. `None` when no
    /// account has the address.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::StoredVariant`] for a stored token kind.
    pub async fn remove_google_account(&self, email: &str) -> Result<Option<RemovedAccount>> {
        let mut transaction = self.pool.begin().await?;
        let removed = sqlx::query_scalar!(
            "DELETE FROM google_accounts WHERE lower(email) = lower($1) RETURNING email",
            email,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(removed) = removed else {
            return Ok(None);
        };
        let token_kinds = grants::token_kinds();
        let deleted = sqlx::query!(
            r#"DELETE FROM secrets WHERE kind = ANY($1::text[]) AND lower(subject) = lower($2)
               RETURNING kind, subject, nonce, ciphertext,
                 EXISTS (SELECT 1 FROM meeting_capture_grants AS shared
                         JOIN settings
                           ON shared.client_id = settings.document -> 'google' ->> 'client_id'
                         WHERE lower(shared.email) = lower(secrets.subject))
                   AS "is_shared!""#,
            &token_kinds as &[&str],
            removed,
        )
        .fetch_all(&mut *transaction)
        .await?;
        sqlx::query!(
            "DELETE FROM meeting_capture_grants WHERE lower(email) = lower($1)",
            removed,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "DELETE FROM source_connections WHERE source_kind = $1 AND lower(account) = lower($2)",
            SourceKind::GoogleCalendar.as_str(),
            removed,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        let tokens = deleted
            .into_iter()
            .map(|row| {
                Ok(SealedGoogleToken {
                    token: row.kind.parse()?,
                    subject: row.subject,
                    sealed: SealedSecret {
                        nonce: row.nonce,
                        ciphertext: row.ciphertext,
                    },
                    sharing: GrantSharing::of(row.is_shared),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(RemovedAccount {
            email: stored_email(&removed)?,
            tokens,
        }))
    }
}
