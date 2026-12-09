//! `lifefs-settings` storage: the one settings row and the sealed secrets (decisions 14, 28).
//! The store keeps the sealed bytes as they are; sealing and the key file stay in settings.

use lifefs_core::GrantToken;
use lifefs_settings::{
    SealedSecret, SecretKind, SecretSlot, SecretWrites, SettingsRepository, SettingsRevision,
    SettingsRow, SettingsWrite,
};

use crate::google_accounts::{GrantSharing, SealedGoogleToken};
use crate::{Error, Result, Store};

impl SettingsRepository for Store {
    type Error = Error;
    /// Each deleted Google refresh token, with whether meeting-capture shares its grant under
    /// the OAuth client the write replaced: other kinds need nothing after the delete.
    type DroppedSecret = SealedGoogleToken;

    async fn settings_row(&self) -> Result<Option<SettingsRow>> {
        let mut connection = self.pool.acquire().await?;
        settings_row_in(&mut connection).await
    }

    async fn put_settings_row(
        &self,
        expected: Option<SettingsRevision>,
        document: serde_json::Value,
        secrets: SecretWrites<'_>,
    ) -> Result<SettingsWrite<SealedGoogleToken>> {
        let mut transaction = self.pool.begin().await?;
        let (written, replaced_client) = match expected {
            None => {
                let written = sqlx::query_scalar!(
                    "INSERT INTO settings (revision, document) VALUES (1, $1)
                     ON CONFLICT (id) DO NOTHING
                     RETURNING revision",
                    document,
                )
                .fetch_optional(&mut *transaction)
                .await?;
                (written, None)
            }
            Some(SettingsRevision(revision)) => {
                // The client that issued the stored tokens. The update below matches the same
                // revision or writes nothing, so this is the document it replaces.
                let replaced_client = sqlx::query_scalar!(
                    "SELECT document -> 'google' ->> 'client_id' FROM settings WHERE revision = $1",
                    revision,
                )
                .fetch_optional(&mut *transaction)
                .await?
                .flatten();
                let written = sqlx::query_scalar!(
                    "UPDATE settings SET revision = revision + 1, document = $2, updated_at = now()
                     WHERE revision = $1
                     RETURNING revision",
                    revision,
                    document,
                )
                .fetch_optional(&mut *transaction)
                .await?;
                (written, replaced_client)
            }
        };
        // A stale write returns before the delete, and dropping the transaction rolls it back.
        let Some(revision) = written else {
            return Ok(SettingsWrite::Stale);
        };
        let dropped = delete_secrets_of_kinds(
            &mut transaction,
            secrets.dropped,
            replaced_client.as_deref(),
        )
        .await?;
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
        let mut connection = self.pool.acquire().await?;
        sealed_secret_in(&mut connection, slot).await
    }

    async fn put_sealed_secret(&self, slot: &SecretSlot, sealed: &SealedSecret) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        put_sealed_in(&mut connection, slot, sealed).await
    }

    async fn delete_secrets(&self, kind: SecretKind) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        delete_secrets_of_kinds(&mut transaction, &[kind], None).await?;
        transaction.commit().await?;
        Ok(())
    }
}

/// `settings_row` on a connection the caller holds, for one transaction over many tables.
pub(crate) async fn settings_row_in(
    connection: &mut sqlx::PgConnection,
) -> Result<Option<SettingsRow>> {
    let row = sqlx::query!("SELECT revision, document FROM settings")
        .fetch_optional(connection)
        .await?;
    Ok(row.map(|row| SettingsRow {
        revision: SettingsRevision(row.revision),
        document: row.document,
    }))
}

/// `sealed_secret` on a connection the caller holds, for one transaction over many tables.
pub(crate) async fn sealed_secret_in(
    connection: &mut sqlx::PgConnection,
    slot: &SecretSlot,
) -> Result<Option<SealedSecret>> {
    let row = sqlx::query!(
        "SELECT nonce, ciphertext FROM secrets WHERE kind = $1 AND subject = $2",
        slot.kind().as_str(),
        slot.subject(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(row.map(|row| SealedSecret {
        nonce: row.nonce,
        ciphertext: row.ciphertext,
    }))
}

/// Stores a secret the settings own. `SettingsService::put_secret` refuses a refresh token slot:
/// a refresh token is stored with its grant by the sign-in or the import that brings it.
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
/// delete itself, so a token a sign-in stores after it is never in the list. Each says whether
/// meeting-capture shares its grant under `issuer`, the client that issued it; with no issuer, none
/// is shared.
async fn delete_secrets_of_kinds(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    kinds: &[SecretKind],
    issuer: Option<&str>,
) -> Result<Vec<SealedGoogleToken>> {
    let kind_names: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
    let deleted = sqlx::query!(
        r#"DELETE FROM secrets WHERE kind = ANY($1::text[])
           RETURNING kind, subject, nonce, ciphertext,
             EXISTS (SELECT 1 FROM meeting_capture_grants AS shared
                     WHERE lower(shared.email) = lower(secrets.subject)
                       AND shared.client_id = $2)
               AS "is_shared!""#,
        &kind_names as &[&str],
        issuer,
    )
    .fetch_all(&mut **transaction)
    .await?;
    let mut tokens = Vec::new();
    for row in deleted {
        let kind: SecretKind = row.kind.parse().map_err(|_| Error::Corrupt {
            field: "secrets.kind",
        })?;
        let Some(token) = grant_token(kind) else {
            continue;
        };
        tokens.push(SealedGoogleToken {
            token,
            subject: row.subject,
            sealed: SealedSecret {
                nonce: row.nonce,
                ciphertext: row.ciphertext,
            },
            sharing: GrantSharing::of(row.is_shared),
        });
    }
    Ok(tokens)
}

/// The grant token a secret kind holds. The other kinds need nothing after a delete.
const fn grant_token(kind: SecretKind) -> Option<GrantToken> {
    match kind {
        SecretKind::GoogleRefreshToken => Some(GrantToken::Account),
        SecretKind::DriveRefreshToken => Some(GrantToken::SplitDrive),
        SecretKind::GoogleClientSecret
        | SecretKind::LlmApiKey
        | SecretKind::TranscriptionApiKey => None,
    }
}
