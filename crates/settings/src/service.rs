//! The settings shell: reads and writes through a `SettingsRepository`, seals and opens secrets
//! with the loaded key, and runs the effects of a command that belong to settings.

use crate::SettingsError;
use crate::api_key::{ApiKey, SecretState};
use crate::command::{SecretEdits, SettingsCommand};
use crate::document::Settings;
use crate::import_merge::{self, SettingsImport};
use crate::key_file::SecretKey;
use crate::repository::{
    SecretWrites, SettingsRepository, SettingsRevision, SettingsRow, SettingsWrite,
};
use crate::secret::{SealedSecret, SecretKind, SecretSlot, SecretValue};

/// How many times `execute` runs a rerunnable command again after losing a race. Two lost
/// races in a row mean a burst of writers, which the caller should see.
const RERUNS_AFTER_STALE_WRITE: u8 = 2;

/// Whether a write changed what was stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    Unchanged,
}

/// What a command's write did. `D` is the repository's [`SettingsRepository::DroppedSecret`].
#[derive(Debug)]
pub struct Executed<D> {
    /// The settings as written.
    pub settings: Settings,
    /// The settings the command applied to: the ones the write replaced.
    pub replaced: Settings,
    /// The secret kinds the command dropped. Empty when it dropped none.
    pub dropped_kinds: Vec<SecretKind>,
    /// What the repository handed back for each secret the write deleted.
    pub dropped_secrets: Vec<D>,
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

    /// Applies `command`, writes the result, deletes the secrets it drops and seals the ones it
    /// stores in one revision-checked write, and returns the settings as written with the
    /// deleted secrets. Every command computes its result from the current settings, so after a
    /// lost race it runs again on the newer ones, up to two more times.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the field, `SettingsError::Seal`,
    /// `SettingsError::StaleWrite` when another writer won (nothing changed then, secrets
    /// included), or `SettingsError::Repository`.
    pub async fn execute(
        &self,
        command: SettingsCommand,
    ) -> Result<Executed<R::DroppedSecret>, SettingsError> {
        let mut reruns_left = RERUNS_AFTER_STALE_WRITE;
        loop {
            match self.execute_once(command.clone()).await {
                Err(SettingsError::StaleWrite) if reruns_left > 0 => reruns_left -= 1,
                outcome => return outcome,
            }
        }
    }

    async fn execute_once(
        &self,
        command: SettingsCommand,
    ) -> Result<Executed<R::DroppedSecret>, SettingsError> {
        let (revision, current) = self.current().await?;
        let (next, edits) = current.apply(command)?;
        // One revision-checked unit: a key must not outlive a moved endpoint, where it would go
        // to the new host, and a write that lost a race must not drop a key it never replaced.
        let dropped_secrets = if next != current || !edits.is_empty() {
            self.write(revision, &next, &edits).await?
        } else {
            Vec::new()
        };
        Ok(Executed {
            settings: next,
            replaced: current,
            dropped_kinds: edits.dropped,
            dropped_secrets,
        })
    }

    /// Deletes the stored key. Clearing a key that is not stored changes nothing, and the
    /// settings revision stays: no setting moves, so no writer can lose an update.
    ///
    /// # Errors
    ///
    /// `SettingsError::Repository`.
    pub async fn clear_api_key(&self, key: ApiKey) -> Result<(), SettingsError> {
        self.repository
            .delete_secrets(key.kind())
            .await
            .map_err(SettingsError::repository)
    }

    /// Seals `value` and stores it in `slot`. Storing the value already there is a no-op. A
    /// refresh token slot is refused: its token is stored with its grant by the sign-in or the
    /// import that brings it, through the store.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the kind for a refresh token slot, `SettingsError::Seal`
    /// or `SettingsError::Repository`.
    pub async fn put_secret(
        &self,
        slot: &SecretSlot,
        value: &SecretValue,
    ) -> Result<WriteOutcome, SettingsError> {
        match slot {
            SecretSlot::GoogleRefreshToken { .. } | SecretSlot::DriveRefreshToken { .. } => {
                return Err(SettingsError::Invalid {
                    field: slot.kind().as_str().to_owned(),
                    reason:
                        "is a refresh token, which a sign-in or `lifefs import mc` stores with \
                             its grant; valid options: google_client_secret, llm_api_key, \
                             transcription_api_key"
                            .to_owned(),
                });
            }
            SecretSlot::GoogleClientSecret
            | SecretSlot::LlmApiKey
            | SecretSlot::TranscriptionApiKey => {}
        }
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

    /// Checks a typed or pasted API key with [`ApiKey::entry`] and stores it. The desktop's
    /// Settings route and `lifefs secrets set` both store keys here.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the key when the text is not a key, `SettingsError::Seal`
    /// or `SettingsError::Repository`.
    pub async fn set_api_key(
        &self,
        key: ApiKey,
        text: &str,
    ) -> Result<WriteOutcome, SettingsError> {
        let value = key.entry(text)?;
        self.put_secret(&key.slot(), &value).await
    }

    /// Whether `key` is stored and opens with this key file. The value never leaves.
    ///
    /// # Errors
    ///
    /// `SettingsError::Repository`.
    pub async fn api_key_state(&self, key: ApiKey) -> Result<SecretState, SettingsError> {
        match self.secret(&key.slot()).await {
            Ok(Some(_)) => Ok(SecretState::Set),
            Ok(None) => Ok(SecretState::NotSet),
            Err(SettingsError::Open { .. }) => Ok(SecretState::Unreadable),
            Err(error) => Err(error),
        }
    }

    /// `value` sealed for `slot`, for a caller that stores it with other rows in one
    /// transaction. The seal binds the slot's kind and subject, so the row must go to that slot.
    ///
    /// # Errors
    ///
    /// `SettingsError::Seal`.
    pub fn seal(
        &self,
        slot: &SecretSlot,
        value: &SecretValue,
    ) -> Result<SealedSecret, SettingsError> {
        self.key.seal(slot, value)
    }

    /// `sealed`, read with other rows by the caller, opened for `slot`.
    ///
    /// # Errors
    ///
    /// `SettingsError::Open` when it was not sealed for `slot` with this key.
    pub fn open(
        &self,
        slot: &SecretSlot,
        sealed: &SealedSecret,
    ) -> Result<SecretValue, SettingsError> {
        self.key.open(slot, sealed)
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
        self.open_sealed(slot, sealed)
    }

    /// Opens a secret a caller read itself, such as inside one transaction over many tables.
    ///
    /// # Errors
    ///
    /// `SettingsError::Seal` when the bytes do not open under this key and slot.
    pub fn open_sealed(
        &self,
        slot: &SecretSlot,
        sealed: Option<SealedSecret>,
    ) -> Result<Option<SecretValue>, SettingsError> {
        sealed
            .map(|sealed| self.key.open(slot, &sealed))
            .transpose()
    }

    /// Merges imported settings into the stored ones, field by field, with no command checks
    /// (decision 100): an imported value fills each field lifefs has not set, and every field
    /// lifefs has set stays. Writes only when a field was filled. Only the merged settings must
    /// validate, so an invalid mc value in a field lifefs keeps does not stop the import.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` when the merged settings do not validate,
    /// `SettingsError::StaleWrite` when another writer stored settings first, or
    /// `SettingsError::Repository`.
    pub async fn import(&self, imported: &Settings) -> Result<SettingsImport, SettingsError> {
        let (revision, current) = self.current().await?;
        let (merged, outcome) = import_merge::merge(&current, imported);
        if outcome.has_filled() {
            merged.validate()?;
            self.write(revision, &merged, &SecretEdits::default())
                .await?;
        }
        Ok(outcome)
    }

    async fn current(&self) -> Result<(Option<SettingsRevision>, Settings), SettingsError> {
        let row = self
            .repository
            .settings_row()
            .await
            .map_err(SettingsError::repository)?;
        Ok((
            row.as_ref().map(|row| row.revision),
            Self::settings_of(row)?,
        ))
    }

    /// The settings a stored row holds: the defaults before the first write. For a caller that
    /// read the row itself, such as inside one transaction over many tables.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` when the stored row no longer parses.
    pub fn settings_of(row: Option<SettingsRow>) -> Result<Settings, SettingsError> {
        match row {
            None => Ok(Settings::default()),
            Some(row) => Ok(Settings::parse(row.document)?),
        }
    }

    async fn write(
        &self,
        expected: Option<SettingsRevision>,
        settings: &Settings,
        edits: &SecretEdits,
    ) -> Result<Vec<R::DroppedSecret>, SettingsError> {
        let document = serde_json::to_value(settings).map_err(|error| SettingsError::Invalid {
            field: "settings".to_owned(),
            reason: error.to_string(),
        })?;
        let stored = edits
            .stored
            .iter()
            .map(|(slot, value)| Ok((slot.clone(), self.key.seal(slot, value)?)))
            .collect::<Result<Vec<_>, SettingsError>>()?;
        let secrets = SecretWrites {
            dropped: &edits.dropped,
            stored: &stored,
        };
        match self
            .repository
            .put_settings_row(expected, document, secrets)
            .await
            .map_err(SettingsError::repository)?
        {
            SettingsWrite::Written { dropped, .. } => Ok(dropped),
            SettingsWrite::Stale => Err(SettingsError::StaleWrite),
        }
    }
}
