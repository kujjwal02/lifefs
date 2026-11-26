//! `lifefs-settings` storage: the one settings row and the sealed secrets (decisions 14, 28).
//! The store keeps the sealed bytes as they are; sealing and the key file stay in settings.

use lifefs_settings::{
    SealedSecret, SecretKind, SecretSlot, SettingsRepository, SettingsRevision, SettingsRow,
    SettingsWrite,
};

use crate::{Error, Result, Store};

impl SettingsRepository for Store {
    type Error = Error;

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
        dropped_secrets: &[SecretKind],
    ) -> Result<SettingsWrite> {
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
        delete_secrets_of_kinds(&mut transaction, dropped_secrets).await?;
        transaction.commit().await?;
        Ok(SettingsWrite::Written(SettingsRevision(revision)))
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
        sqlx::query!(
            "INSERT INTO secrets (kind, subject, nonce, ciphertext) VALUES ($1, $2, $3, $4)
             ON CONFLICT (kind, subject) DO UPDATE
                 SET nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = now()",
            slot.kind().as_str(),
            slot.subject(),
            sealed.nonce,
            sealed.ciphertext,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn delete_secrets(&self, kind: SecretKind) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        delete_secrets_of_kinds(&mut transaction, &[kind]).await?;
        transaction.commit().await?;
        Ok(())
    }
}

async fn delete_secrets_of_kinds(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    kinds: &[SecretKind],
) -> Result<()> {
    let kind_names: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
    sqlx::query!(
        "DELETE FROM secrets WHERE kind = ANY($1::text[])",
        &kind_names as &[&str],
    )
    .execute(&mut **transaction)
    .await?;
    // A grant row says which secret holds the account's token, so it goes with the token.
    // `token_kind` takes only the refresh token kinds; other kinds match no row.
    sqlx::query!(
        "DELETE FROM google_account_grants WHERE token_kind = ANY($1::text[])",
        &kind_names as &[&str],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}
