use lifefs_core::ClosedSet;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::digest::Sha256Digest;

/// mc's `settings.toml` without its secret values. Each secret appears as a [`SecretRef`]; its
/// value travels in a [`SecretRecord`] of its own.
#[derive(Serialize)]
pub struct SettingsRecord {
    pub my_name: Option<String>,
    /// `None`: mc's default, `~/knowledge`.
    pub vault_dir: Option<String>,
    /// IANA name. `None`: the device zone.
    pub time_zone: Option<String>,
    pub google_client_id: Option<String>,
    pub google_accounts: Vec<String>,
    pub llm: LlmConfig,
    pub transcription: TranscriptionConfig,
    pub drive: DriveConfig,
    pub slack: SlackConfig,
    pub meet: MeetConfig,
    pub secrets: Vec<SecretRef>,
}

#[derive(Serialize)]
pub struct LlmConfig {
    pub provider: Option<LlmProvider>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub effort: Option<McEffort>,
    pub glossary: Vec<String>,
    pub claude_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmProvider {
    Anthropic,
    OpenaiCompatible,
    ClaudeCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McEffort {
    Low,
    Medium,
    High,
}

#[derive(Serialize)]
pub struct TranscriptionConfig {
    pub provider: Option<TranscriptionProvider>,
    pub model: Option<String>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TranscriptionProvider {
    Deepgram,
    Wispr,
}

#[derive(Serialize)]
pub struct DriveConfig {
    pub enabled: bool,
    pub account: Option<String>,
    pub root_folder: String,
}

/// mc's `[slack]`, with mc's defaults for absent keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SlackConfig {
    pub read_captions: bool,
    pub auto_start_captions: bool,
    pub min_huddle_seconds: u32,
}

impl Default for SlackConfig {
    fn default() -> Self {
        Self {
            read_captions: true,
            auto_start_captions: true,
            min_huddle_seconds: 120,
        }
    }
}

/// mc's `[meet]`, with mc's default for an absent key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MeetConfig {
    pub hide_captions: bool,
}

impl Default for MeetConfig {
    fn default() -> Self {
        Self {
            hide_captions: true,
        }
    }
}

/// Which secret, without its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretRef {
    pub kind: SecretKind,
    /// The Google account for a refresh token; empty when the kind has one value.
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SecretKind {
    GoogleClientSecret,
    GoogleRefreshToken,
    DriveRefreshToken,
    DeepgramApiKey,
    LlmApiKey,
}

impl ClosedSet for SecretKind {
    const FIELD: &'static str = "secret_kind";
}

/// One secret for the secret store. The value passes through untouched.
pub struct SecretRecord {
    pub kind: SecretKind,
    pub subject: String,
    pub value: SecretValue,
}

impl SecretRecord {
    /// Fingerprint for the re-import check: a SHA-256 of a long random token reveals nothing.
    pub(crate) fn digest(&self) -> Sha256Digest {
        let mut bytes = Vec::new();
        for part in [self.kind.as_str(), &self.subject, self.value.expose()] {
            bytes.extend_from_slice(part.as_bytes());
            bytes.push(0);
        }
        Sha256Digest::of(&bytes)
    }
}

/// A secret value. No `Debug`, `Display` or `Serialize`, so it cannot reach a log or a report
/// by accident; [`SecretValue::expose`] is the one way out.
pub struct SecretValue(String);

impl SecretValue {
    pub(crate) const fn new(value: String) -> Self {
        Self(value)
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}
