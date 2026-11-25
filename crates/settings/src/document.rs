//! The server's settings document: the shape that callers read and write. Secrets are not part of
//! it; they live in the secrets table (see `secret.rs`).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::media::MediaSettings;
use crate::notes::NotesSettings;

/// Every server setting. Absent fields take their defaults, so an older document keeps loading.
/// Enter through `Settings::parse`, which also runs `validate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// The name that replaces the local user's speaker label in notes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub my_name: Option<String>,
    /// The IANA time zone for note names and shown times. Absent: Asia/Kolkata (IST), never the host zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    pub notes: NotesSettings,
    pub google: GoogleSettings,
    pub llm: LlmSettings,
    pub transcription: TranscriptionSettings,
    pub drive: DriveSettings,
    pub slack: SlackSettings,
    pub media: MediaSettings,
}

/// Whether an account keeps recordings in its Drive. `media.archive_enabled` needs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveAccount {
    Chosen,
    NotChosen,
}

impl Settings {
    /// Whether an account keeps recordings: the one place the archive switch and its readers
    /// learn it.
    #[must_use]
    pub const fn archive_account(&self) -> ArchiveAccount {
        if self.drive.account.is_some() {
            ArchiveAccount::Chosen
        } else {
            ArchiveAccount::NotChosen
        }
    }
}

/// The Google OAuth client and the signed-in calendar accounts. The client secret and refresh
/// tokens are secrets. `client_id` changes only through `SettingsCommand::ChangeGoogleClient`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct GoogleSettings {
    /// The "Desktop app" OAuth client id, ending in `.apps.googleusercontent.com`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Signed-in accounts, in tie-break order: on an equal calendar match the first one wins.
    pub accounts: Vec<String>,
}

/// The model that writes the notes. `provider` and `base_url` change only through
/// `SettingsCommand::ChangeLlmEndpoint`, which also drops the key of the old endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct LlmSettings {
    /// Absent: extraction is off and notes carry only the transcript.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<LlmProvider>,
    /// The provider's default when absent; required for `openai-compatible`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `openai-compatible` only, for example `https://openrouter.ai/api/v1`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// `claude-code` only. Claude Code's own default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    /// `claude-code` only. The Claude Code profile folder that every `claude` run uses, as an
    /// absolute path, for example `/Users/me/.claude-personal`. Claude Code's own default
    /// profile when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_config_dir: Option<PathBuf>,
    /// Names and terms the captions often mishear, given to the model to spell right.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub glossary: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LlmProvider {
    /// The Anthropic API, with the `llm_api_key` secret.
    Anthropic,
    /// Any endpoint that speaks the `OpenAI` Chat Completions API, such as `OpenRouter` or Ollama.
    OpenaiCompatible,
    /// A signed-in Claude Code, billed to the user's Claude plan.
    ClaudeCode,
}

impl LlmProvider {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenaiCompatible => "openai-compatible",
            Self::ClaudeCode => "claude-code",
        }
    }

    /// The model used when the settings name none.
    #[must_use]
    pub const fn default_model(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("claude-haiku-5-5"),
            Self::ClaudeCode => Some("sonnet"),
            Self::OpenaiCompatible => None,
        }
    }

    /// Whether the provider sends the `llm_api_key` secret. Claude Code signs in on its own.
    #[must_use]
    pub const fn takes_api_key(self) -> bool {
        match self {
            Self::Anthropic | Self::OpenaiCompatible => true,
            Self::ClaudeCode => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Effort {
    Low,
    Medium,
    High,
}

/// The speech-to-text service that transcribes the parts of a call its captions got wrong.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct TranscriptionSettings {
    /// Absent: captions only, no fallback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<TranscriptionProvider>,
    /// The provider's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The provider's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TranscriptionProvider {
    /// Deepgram's prerecorded API, with the `transcription_api_key` secret.
    Deepgram,
}

impl TranscriptionProvider {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Deepgram => "deepgram",
        }
    }

    /// The model used when the settings name none.
    #[must_use]
    pub const fn default_model(self) -> &'static str {
        match self {
            Self::Deepgram => "nova-3",
        }
    }

    /// The language used when the settings name none. `multi` covers Hindi-English
    /// code-switching.
    #[must_use]
    pub const fn default_language(self) -> &'static str {
        match self {
            Self::Deepgram => "multi",
        }
    }
}

/// The Drive account that keeps call media. It signs in apart from the calendar accounts, for the
/// `drive.file` scope only. Its refresh token is the `drive_refresh_token` secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct DriveSettings {
    /// Written by the Drive sign-in. `media.archive_enabled` needs it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The top folder in My Drive for everything lifefs uploads.
    pub root_folder: String,
}

impl Default for DriveSettings {
    fn default() -> Self {
        Self {
            account: None,
            // meeting-capture's name, so imported media and new uploads share one folder.
            root_folder: "Meeting capture".to_owned(),
        }
    }
}

/// Slack huddles. The caption reader's own switches are desktop settings (phase 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SlackSettings {
    /// A shorter huddle writes no note.
    pub min_huddle_seconds: u32,
}

impl Default for SlackSettings {
    fn default() -> Self {
        Self {
            min_huddle_seconds: 120,
        }
    }
}
