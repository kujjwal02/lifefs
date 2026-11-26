//! The secrets lifefs keeps, named by slot, and the sealed form the store holds.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::SettingsError;

/// The kinds of secret meeting-capture kept in its settings file. The store's `secrets.kind`
/// column holds `as_str`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// The Google OAuth client secret, one per client.
    GoogleClientSecret,
    /// A Google account's refresh token, one per account, with every scope the account granted.
    GoogleRefreshToken,
    /// A Drive-only refresh token from the old split Drive sign-in. The account's next sign-in
    /// replaces it with its `GoogleRefreshToken`.
    DriveRefreshToken,
    /// The key for `llm.provider` `anthropic` or `openai-compatible`.
    LlmApiKey,
    /// The key for `transcription.provider`.
    TranscriptionApiKey,
}

impl SecretKind {
    pub const ALL: &'static [Self] = &[
        Self::GoogleClientSecret,
        Self::GoogleRefreshToken,
        Self::DriveRefreshToken,
        Self::LlmApiKey,
        Self::TranscriptionApiKey,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoogleClientSecret => "google_client_secret",
            Self::GoogleRefreshToken => "google_refresh_token",
            Self::DriveRefreshToken => "drive_refresh_token",
            Self::LlmApiKey => "llm_api_key",
            Self::TranscriptionApiKey => "transcription_api_key",
        }
    }
}

impl fmt::Display for SecretKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for SecretKind {
    type Err = SettingsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| SettingsError::Invalid {
                field: "secret_kind".to_owned(),
                reason: format!(
                    "{text:?} is not a secret kind; valid options: {}",
                    Self::ALL
                        .iter()
                        .map(|kind| kind.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })
    }
}

/// One stored secret: its kind and, for per-account kinds, the account email.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecretSlot {
    GoogleClientSecret,
    GoogleRefreshToken { account: String },
    DriveRefreshToken { account: String },
    LlmApiKey,
    TranscriptionApiKey,
}

impl SecretSlot {
    #[must_use]
    pub const fn kind(&self) -> SecretKind {
        match self {
            Self::GoogleClientSecret => SecretKind::GoogleClientSecret,
            Self::GoogleRefreshToken { .. } => SecretKind::GoogleRefreshToken,
            Self::DriveRefreshToken { .. } => SecretKind::DriveRefreshToken,
            Self::LlmApiKey => SecretKind::LlmApiKey,
            Self::TranscriptionApiKey => SecretKind::TranscriptionApiKey,
        }
    }

    /// The store's `secrets.subject` column: the account email, or `""` for a one-per-kind secret.
    #[must_use]
    pub fn subject(&self) -> &str {
        match self {
            Self::GoogleRefreshToken { account } | Self::DriveRefreshToken { account } => account,
            Self::GoogleClientSecret | Self::LlmApiKey | Self::TranscriptionApiKey => "",
        }
    }
}

/// A secret in clear text. `Debug` prints a marker, and there is no `Display`, so a stray log
/// line cannot print it. The text is zeroized when the value drops.
#[derive(Clone)]
pub struct SecretValue(Zeroizing<String>);

impl PartialEq for SecretValue {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for SecretValue {}

impl SecretValue {
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// The clear text, for the one request that sends it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretValue(<set>)")
    }
}

/// A secret sealed with XChaCha20-Poly1305 under the secrets key file. The store keeps these
/// bytes as they are and never sees the clear text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedSecret {
    /// 24 random bytes, new for every seal.
    pub nonce: Vec<u8>,
    /// The ciphertext with its 16-byte tag at the end.
    pub ciphertext: Vec<u8>,
}
