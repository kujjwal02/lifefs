//! What a caller can ask of the settings, as values. Each command computes its result from the
//! settings read inside the write, so a lost race runs it again on the newer settings and keeps
//! both writes. The commands that drop or store a secret name it: `Settings::apply` returns the
//! secret edits, which the settings write makes in its own transaction.

use std::path::PathBuf;

use crate::document::{LlmProvider, Settings};
use crate::secret::{SecretKind, SecretSlot, SecretValue};
use crate::{ServerZone, SettingsError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCommand {
    /// Point extraction at another provider, base URL or model. The stored key belongs to the
    /// old endpoint, and sending it to a new host would leak it, so a provider or base URL change
    /// drops it. The model travels with them because a model name belongs to one provider.
    /// `llm.effort` and `llm.claude_config_dir` are Claude Code's: a move to `anthropic` or
    /// `openai-compatible` drops them, and a move to none or `claude-code` keeps them.
    ChangeLlmEndpoint {
        provider: Option<LlmProvider>,
        base_url: Option<String>,
        model: Option<String>,
    },
    /// Use another Google OAuth client. Google issued the stored secret and every refresh token
    /// to the old client, and they fail with a new one, so a change drops them. The first client
    /// replaces none and drops nothing. A `client_secret` is stored in the same write, so no
    /// write follows the drop.
    ChangeGoogleClient {
        client_id: Option<String>,
        client_secret: Option<SecretValue>,
    },
    /// Change one field of the settings read inside the write, so a change made by another
    /// writer since the caller last read stays.
    SetField(FieldChange),
}

/// One setting a caller changes alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldChange {
    MyName(Option<String>),
    TimeZone(Option<ServerZone>),
    NotesFolder(PathBuf),
    /// Applies only while the Drive copy is on: the purge needs a verified Drive copy.
    MediaPurgeEnabled(bool),
    /// The folder in My Drive new recordings go to. `validate` refuses a blank name or a `/`.
    DriveRootFolder(String),
}

/// Whether `llm.effort` and `llm.claude_config_dir` stay under `provider`. Off keeps them, so
/// turning notes off and on again keeps the owner's Claude Code profile.
const fn keeps_claude_code_fields(provider: Option<LlmProvider>) -> bool {
    match provider {
        None | Some(LlmProvider::ClaudeCode) => true,
        Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => false,
    }
}

/// The secrets a command changes: every secret of each `dropped` kind goes, then each `stored`
/// value is sealed into its slot.
#[derive(Debug, Clone, Default)]
pub(crate) struct SecretEdits {
    pub(crate) dropped: Vec<SecretKind>,
    pub(crate) stored: Vec<(SecretSlot, SecretValue)>,
}

impl SecretEdits {
    fn dropping(dropped: Vec<SecretKind>) -> Self {
        Self {
            dropped,
            stored: Vec::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.dropped.is_empty() && self.stored.is_empty()
    }
}

impl Settings {
    /// The settings after `command`, and the secrets the write changes. Pure.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the field when the result does not validate.
    pub(crate) fn apply(
        &self,
        command: SettingsCommand,
    ) -> Result<(Self, SecretEdits), SettingsError> {
        let (next, edits) = match command {
            SettingsCommand::ChangeLlmEndpoint {
                provider,
                base_url,
                model,
            } => {
                let (next, dropped) = self.with_llm_endpoint(provider, base_url, model);
                (next, SecretEdits::dropping(dropped))
            }
            SettingsCommand::ChangeGoogleClient {
                client_id,
                client_secret,
            } => {
                let is_other_client =
                    self.google.client_id.is_some() && client_id != self.google.client_id;
                let dropped = if is_other_client {
                    vec![
                        SecretKind::GoogleClientSecret,
                        SecretKind::GoogleRefreshToken,
                        SecretKind::DriveRefreshToken,
                    ]
                } else {
                    Vec::new()
                };
                let stored = client_secret
                    .map(|secret| (SecretSlot::GoogleClientSecret, secret))
                    .into_iter()
                    .collect();
                let mut next = self.clone();
                next.google.client_id = client_id;
                (next, SecretEdits { dropped, stored })
            }
            SettingsCommand::SetField(change) => (self.with_field(change)?, SecretEdits::default()),
        };
        next.validate()?;
        Ok((next, edits))
    }

    fn with_field(&self, change: FieldChange) -> Result<Self, SettingsError> {
        let mut next = self.clone();
        match change {
            FieldChange::MyName(name) => next.my_name = name,
            FieldChange::TimeZone(zone) => next.time_zone = zone,
            FieldChange::NotesFolder(folder) => {
                next.notes.folder = Some(folder);
                // Only the folder choice reads the disk: with the stored folder on an unplugged
                // drive, every other save, turning media purge off included, must still go
                // through.
                next.notes.ensure_folder_exists()?;
            }
            FieldChange::MediaPurgeEnabled(is_enabled) => next.media.purge_enabled = is_enabled,
            FieldChange::DriveRootFolder(folder) => next.drive.root_folder = folder,
        }
        Ok(next)
    }

    fn with_llm_endpoint(
        &self,
        provider: Option<LlmProvider>,
        base_url: Option<String>,
        model: Option<String>,
    ) -> (Self, Vec<SecretKind>) {
        let is_same_endpoint = provider == self.llm.provider && base_url == self.llm.base_url;
        let mut next = self.clone();
        next.llm.provider = provider;
        next.llm.base_url = base_url;
        next.llm.model = model;
        if !keeps_claude_code_fields(provider) {
            next.llm.effort = None;
            next.llm.claude_config_dir = None;
        }
        // An imported `llm_api_key` belongs to the endpoint it came with.
        let dropped_secrets = if is_same_endpoint {
            Vec::new()
        } else {
            vec![SecretKind::LlmApiKey]
        };
        (next, dropped_secrets)
    }
}
