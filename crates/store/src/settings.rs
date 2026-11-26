//! `lifefs-settings` storage: the one settings row and the sealed secrets (decisions 14, 28).
//! The store keeps the sealed bytes as they are; sealing and the key file stay in settings.

use lifefs_core::GrantToken;
use lifefs_settings::{
    SealedSecret, SecretKind, SecretSlot, SecretWrites, SettingsRepository, SettingsRevision,
    SettingsRow, SettingsWrite,
};

use crate::google_accounts::SealedGoogleToken;
use crate::{Error, Result, Store};

impl SettingsRepository for Store {
    type Error = Error;
    /// Each deleted Google refresh token: other kinds need nothing after the delete.
    type DroppedSecret = SealedGoogleToken;

    async fn settings_row(&self) -> Result<Option<SettingsRow>> {
        let row = sqlx::query!("SELECT revision, document FROM settings")
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|row| SettingsRow {
            revision: SettingsRevision(row.revision),
            document: row.document,
        }))
    }

    async fn put_settings_row(
        &self,
        expected: Option<SettingsRevision>,
        document: serde_json::Value,
        secrets: SecretWrites<'_>,
    ) -> Result<SettingsWrite<SealedGoogleToken>> {
        let mut transaction = self.pool.begin().await?;
        let written = match expected {
            None => {
                sqlx::query_scalar!(
                    "INSERT INTO settings (revision, document) VALUES (1, $1)
                     ON CONFLICT (id) DO NOTHING
                     RETURNING revision",
                    document,
                )
                .fetch_optional(&mut *transaction)
                .await?
            }
            Some(SettingsRevision(revision)) => {
                sqlx::query_scalar!(
                    "UPDATE settings SET revision = revision + 1, document = $2, updated_at = now()
                     WHERE revision = $1
                     RETURNING revision",
                    revision,
                    document,
                )
                .fetch_optional(&mut *transaction)
                .await?
            }
        };
        // A stale write returns before the delete, and dropping the transaction rolls it back.
        let Some(revision) = written else {
            return Ok(SettingsWrite::Stale);
        };
        let dropped = delete_secrets_of_kinds(&mut transaction, secrets.dropped).await?;
        for (slot, sealed) in secrets.stored {
            put_sealed_in(&mut transaction, slot, sealed).await?;
        }
        transaction.commit().await?;
        Ok(SettingsWrite::Written {
            revision: SettingsRevision(revision),
            dropped,
        })
    }

    async fn sealed_secret(&self, slot: &SecretSlot) -> Result<Option<SealedSecret>> {
        let row = sqlx::query!(
            "SELECT nonce, ciphertext FROM secrets WHERE kind = $1 AND subject = $2",
            slot.kind().as_str(),
            slot.subject(),
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| SealedSecret {
            nonce: row.nonce,
            ciphertext: row.ciphertext,
        }))
    }

    async fn put_sealed_secret(&self, slot: &SecretSlot, sealed: &SealedSecret) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        put_sealed_in(&mut connection, slot, sealed).await
    }

    async fn delete_secrets(&self, kind: SecretKind) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        delete_secrets_of_kinds(&mut transaction, &[kind]).await?;
        transaction.commit().await?;
        Ok(())
    }
}

/// Stores a secret of a kind with no token origin. A refresh token is stored with its origin by
/// the sign-in or the import that brings it, so the table's check refuses one here.
async fn put_sealed_in(
    connection: &mut sqlx::PgConnection,
    slot: &SecretSlot,
    sealed: &SealedSecret,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO secrets (kind, subject, nonce, ciphertext) VALUES ($1, $2, $3, $4)
         ON CONFLICT (kind, subject) DO UPDATE
             SET nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = now()",
        slot.kind().as_str(),
        slot.subject(),
        sealed.nonce,
        sealed.ciphertext,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Deletes every secret of `kinds` and returns the deleted Google refresh tokens, read by the
/// delete itself, so a token a sign-in stores after it is never in the list.
async fn delete_secrets_of_kinds(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    kinds: &[SecretKind],
) -> Result<Vec<SealedGoogleToken>> {
    let kind_names: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
    let deleted = sqlx::query!(
        "DELETE FROM secrets WHERE kind = ANY($1::text[])
         RETURNING kind, subject, nonce, ciphertext, token_origin",
        &kind_names as &[&str],
    )
    .fetch_all(&mut **transaction)
    .await?;
    deleted
        .into_iter()
        // A kind that is no refresh token, such as the client secret, needs nothing after the
        // delete.
        .filter_map(|row| {
            let token = row.kind.parse::<GrantToken>().ok()?;
            Some(SealedGoogleToken::from_row(
                token,
                row.subject,
                SealedSecret {
                    nonce: row.nonce,
                    ciphertext: row.ciphertext,
                },
                row.token_origin.as_deref(),
            ))
        })
        .collect()
}
