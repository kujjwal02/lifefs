//! What a caller can ask of the settings, as values. A save never drops a secret: the commands
//! that do are their own variants, and `Settings::apply` names the secret kinds they drop.

use std::path::PathBuf;

use crate::SettingsError;
use crate::document::{LlmProvider, Settings};
use crate::secret::SecretKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCommand {
    /// Replace every setting. Refused when it changes `llm.provider`, `llm.base_url` or
    /// `google.client_id`: those have their own commands.
    Save(Box<Settings>),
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
    /// to the old client, and they fail with a new one, so a change drops them.
    ChangeGoogleClient { client_id: Option<String> },
    /// Change one field of the settings read inside the write, so a change made by another
    /// writer since the caller last read stays.
    SetField(FieldChange),
}

impl SettingsCommand {
    /// Whether the command computes its result from the settings read inside the write, so a
    /// lost race can run it again on the newer settings and keep both writes. A `Save` carries
    /// the caller's whole copy, which a rerun would apply over the other writer's change.
    pub(crate) const fn is_rerunnable(&self) -> bool {
        match self {
            Self::ChangeLlmEndpoint { .. }
            | Self::ChangeGoogleClient { .. }
            | Self::SetField(_) => true,
            Self::Save(_) => false,
        }
    }
}

/// One setting a caller changes alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldChange {
    MyName(Option<String>),
    TimeZone(Option<String>),
    NotesFolder(PathBuf),
    /// Turning it on needs an account that keeps recordings. The store holds that account, so
    /// the caller with store access checks it.
    MediaArchiveEnabled(bool),
    MediaPurgeEnabled(bool),
}

fn needs_command(field: &str, command: &str) -> SettingsError {
    SettingsError::Invalid {
        field: field.to_owned(),
        reason: format!("a save cannot change it; use the {command} command"),
    }
}

/// Whether `llm.effort` and `llm.claude_config_dir` stay under `provider`. Off keeps them, so
/// turning notes off and on again keeps the owner's Claude Code profile.
const fn keeps_claude_code_fields(provider: Option<LlmProvider>) -> bool {
    match provider {
        None | Some(LlmProvider::ClaudeCode) => true,
        Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => false,
    }
}

impl Settings {
    /// The settings after `command`, and the kinds of secret the write deletes. Pure.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the field when the result does not validate or a save
    /// changes a field that has its own command.
    pub(crate) fn apply(
        &self,
        command: SettingsCommand,
    ) -> Result<(Self, Vec<SecretKind>), SettingsError> {
        let (next, dropped_secrets) = match command {
            SettingsCommand::Save(next) => {
                if next.llm.provider != self.llm.provider {
                    return Err(needs_command("llm.provider", "change-llm-endpoint"));
                }
                if next.llm.base_url != self.llm.base_url {
                    return Err(needs_command("llm.base_url", "change-llm-endpoint"));
                }
                if next.google.client_id != self.google.client_id {
                    return Err(needs_command("google.client_id", "change-google-client"));
                }
                (*next, Vec::new())
            }
            SettingsCommand::ChangeLlmEndpoint {
                provider,
                base_url,
                model,
            } => self.with_llm_endpoint(provider, base_url, model),
            SettingsCommand::ChangeGoogleClient { client_id } => {
                let dropped_secrets = if client_id == self.google.client_id {
                    Vec::new()
                } else {
                    vec![
                        SecretKind::GoogleClientSecret,
                        SecretKind::GoogleRefreshToken,
                        SecretKind::DriveRefreshToken,
                    ]
                };
                let mut next = self.clone();
                next.google.client_id = client_id;
                (next, dropped_secrets)
            }
            SettingsCommand::SetField(change) => (self.with_field(change), Vec::new()),
        };
        next.validate()?;
        Ok((next, dropped_secrets))
    }

    fn with_field(&self, change: FieldChange) -> Self {
        let mut next = self.clone();
        match change {
            FieldChange::MyName(name) => next.my_name = name,
            FieldChange::TimeZone(zone) => next.time_zone = zone,
            FieldChange::NotesFolder(folder) => next.notes.folder = Some(folder),
            FieldChange::MediaArchiveEnabled(is_enabled) => next.media.archive_enabled = is_enabled,
            FieldChange::MediaPurgeEnabled(is_enabled) => next.media.purge_enabled = is_enabled,
        }
        next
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
