//! The settings shell: reads and writes through a `SettingsRepository`, seals and opens secrets
//! with the loaded key, and runs the effects of a command that belong to settings.

use crate::SettingsError;
use crate::command::{SettingsCommand, SettingsEffect};
use crate::document::Settings;
use crate::key_file::SecretKey;
use crate::repository::{SettingsRepository, SettingsRevision, SettingsWrite};
use crate::secret::{SecretKind, SecretSlot, SecretValue};

/// Work a command leaves for the caller, because it belongs to another module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowUp {
    /// Queue an extraction job for each meeting whose note has none.
    QueueMissingExtractions,
}

/// Whether a write changed what was stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    Unchanged,
}

/// What importing settings did. Stored settings always win over imported ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsImport {
    /// No settings were stored. The imported ones are stored now.
    Written,
    /// The stored settings equal the imported ones.
    Unchanged,
    /// Other settings are stored. They stay, and the imported ones are dropped.
    KeptStored,
}

pub struct SettingsService<R> {
    repository: R,
    key: SecretKey,
}

impl<R: SettingsRepository> SettingsService<R> {
    #[must_use]
    pub fn new(repository: R, key: SecretKey) -> Self {
        Self { repository, key }
    }

    /// The current settings: the defaults before the first write.
    ///
    /// # Errors
    ///
    /// `SettingsError::Repository`, or `SettingsError::Invalid` when the stored row no longer
    /// parses.
    pub async fn settings(&self) -> Result<Settings, SettingsError> {
        Ok(self.current().await?.1)
    }

    /// Applies `command`, writes the result and deletes the secrets it drops in one
    /// revision-checked write, and returns the work left for the caller.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the field, `SettingsError::StaleWrite` when another writer
    /// won (nothing changed then, secrets included), or `SettingsError::Repository`.
    pub async fn execute(&self, command: SettingsCommand) -> Result<Vec<FollowUp>, SettingsError> {
        let (revision, current) = self.current().await?;
        let (next, effects) = current.apply(command)?;
        let mut dropped_secrets = Vec::new();
        let mut follow_ups = Vec::new();
        for effect in effects {
            match effect {
                SettingsEffect::DeleteSecrets(kind) => dropped_secrets.push(kind),
                SettingsEffect::QueueMissingExtractions => {
                    follow_ups.push(FollowUp::QueueMissingExtractions);
                }
            }
        }
        // One revision-checked unit: a key must not outlive a moved endpoint, where it would go
        // to the new host, and a write that lost a race must not drop a key it never replaced.
        if next != current || !dropped_secrets.is_empty() {
            self.write(revision, &next, &dropped_secrets).await?;
        }
        Ok(follow_ups)
    }

    /// Seals `value` and stores it in `slot`. Storing the value already there is a no-op.
    ///
    /// # Errors
    ///
    /// `SettingsError::Seal` or `SettingsError::Repository`.
    pub async fn put_secret(
        &self,
        slot: &SecretSlot,
        value: &SecretValue,
    ) -> Result<WriteOutcome, SettingsError> {
        // A row sealed under a lost key is replaced: entering the secret again is the recovery.
        match self.secret(slot).await {
            Ok(Some(stored)) if stored == *value => return Ok(WriteOutcome::Unchanged),
            Ok(_) | Err(SettingsError::Open { .. }) => {}
            Err(error) => return Err(error),
        }
        let sealed = self.key.seal(slot, value)?;
        self.repository
            .put_sealed_secret(slot, &sealed)
            .await
            .map_err(SettingsError::repository)?;
        Ok(WriteOutcome::Written)
    }

    /// The import ledger's keyed digest of a secret. See [`SecretKey::import_ledger_digest`].
    #[must_use]
    pub fn import_ledger_digest(&self, slot: &SecretSlot, value: &SecretValue) -> [u8; 32] {
        self.key.import_ledger_digest(slot, value)
    }

    /// The secret in `slot`, opened.
    ///
    /// # Errors
    ///
    /// `SettingsError::Open` when it does not open with this key, or `SettingsError::Repository`.
    pub async fn secret(&self, slot: &SecretSlot) -> Result<Option<SecretValue>, SettingsError> {
        let sealed = self
            .repository
            .sealed_secret(slot)
            .await
            .map_err(SettingsError::repository)?;
        sealed
            .map(|sealed| self.key.open(slot, &sealed))
            .transpose()
    }

    /// Writes imported settings as they are, with no command checks, when none are stored yet.
    /// Settings already stored stay as they are, equal or not: the user set them in lifefs.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid`, `SettingsError::StaleWrite` when another writer stored settings
    /// first, or `SettingsError::Repository`.
    pub async fn import(&self, imported: &Settings) -> Result<SettingsImport, SettingsError> {
        imported.validate()?;
        let (revision, current) = self.current().await?;
        if revision.is_none() {
            self.write(None, imported, &[]).await?;
            Ok(SettingsImport::Written)
        } else if current == *imported {
            Ok(SettingsImport::Unchanged)
        } else {
            Ok(SettingsImport::KeptStored)
        }
    }

    async fn current(&self) -> Result<(Option<SettingsRevision>, Settings), SettingsError> {
        let row = self
            .repository
            .settings_row()
            .await
            .map_err(SettingsError::repository)?;
        match row {
            None => Ok((None, Settings::default())),
            Some(row) => Ok((Some(row.revision), Settings::parse(row.document)?)),
        }
    }

    async fn write(
        &self,
        expected: Option<SettingsRevision>,
        settings: &Settings,
        dropped_secrets: &[SecretKind],
    ) -> Result<(), SettingsError> {
        let document = serde_json::to_value(settings).map_err(|error| SettingsError::Invalid {
            field: "settings".to_owned(),
            reason: error.to_string(),
        })?;
        match self
            .repository
            .put_settings_row(expected, document, dropped_secrets)
            .await
            .map_err(SettingsError::repository)?
        {
            SettingsWrite::Written(_) => Ok(()),
            SettingsWrite::Stale => Err(SettingsError::StaleWrite),
        }
    }
}
