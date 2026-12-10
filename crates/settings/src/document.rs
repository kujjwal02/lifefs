//! The server's settings document: the shape that callers read and write. Secrets are not part of
//! it; they live in the secrets table (see `secret.rs`).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ServerZone;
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
    /// The IANA time zone for note names and shown times, checked as it enters. Absent:
    /// Asia/Kolkata (IST), never the host zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub time_zone: Option<ServerZone>,
    pub notes: NotesSettings,
    pub google: GoogleSettings,
    pub llm: LlmSettings,
    pub transcription: TranscriptionSettings,
    pub drive: DriveSettings,
    pub slack: SlackSettings,
    pub media: MediaSettings,
}

/// The zone notes use while `time_zone` is absent: IST, never the host zone.
pub const DEFAULT_TIME_ZONE: &str = "Asia/Kolkata";

impl Settings {
    /// The zone notes use now: the stored one, else `DEFAULT_TIME_ZONE`.
    #[must_use]
    pub fn time_zone_in_effect(&self) -> ServerZone {
        self.time_zone
            .clone()
            .unwrap_or_else(ServerZone::server_default)
    }
}

/// The Google OAuth client. Its secret is a secret. `client_id` changes only through
/// `SettingsCommand::ChangeGoogleClient`. The signed-in accounts live in the store's
/// `google_accounts` table, not here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct GoogleSettings {
    /// The "Desktop app" OAuth client id, ending in `.apps.googleusercontent.com`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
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

/// The provider that writes notes, as `llm.provider` stores it. Claude Code is the only one with
/// a runner; a settings import can store the other two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema), schema(as = LlmProviderName))]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[derive(strum::EnumString)]
#[strum(serialize_all = "kebab-case")]
pub enum Effort {
    Low,
    Medium,
    High,
}

/// The speech-to-text engine for a call with no caption lines (decision 151). A call with
/// captions gets no speech-to-text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct TranscriptionSettings {
    /// Absent: `local`. An import keeps the absent value apart from one the owner set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<TranscriptionProvider>,
    /// Kept from an import. No request reads it: the Mac picks its Deepgram model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Kept from an import. No request reads it: the desktop `call_language` names the language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl TranscriptionSettings {
    /// The engine a call with no captions is transcribed on: the stored provider, else `local`.
    #[must_use]
    pub fn provider_in_effect(&self) -> TranscriptionProvider {
        self.provider.unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(
    feature = "utoipa",
    derive(utoipa::ToSchema),
    schema(as = TranscriptionProviderName)
)]
#[serde(rename_all = "kebab-case")]
pub enum TranscriptionProvider {
    /// Parakeet and the voice detector on the Mac. No audio leaves the Mac.
    #[default]
    Local,
    /// Parakeet on the Mac, and Deepgram's prerecorded API through the server, with the
    /// `transcription_api_key` secret, for the speech Parakeet cannot hear: a window Parakeet
    /// left empty, a language it does not cover, and the spoken-language check (decision 120).
    Deepgram,
}

impl TranscriptionProvider {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Deepgram => "deepgram",
        }
    }
}

/// Where the call media archive puts files in Drive. The Google account that keeps recordings is
/// the store's `google_drive_copy`, not a setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct DriveSettings {
    /// The top folder in My Drive for everything lifefs uploads.
    pub root_folder: String,
}

impl Default for DriveSettings {
    fn default() -> Self {
        Self {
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
