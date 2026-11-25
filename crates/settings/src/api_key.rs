//! The API keys the owner types in: the transcription key and the notes model key. Both are
//! one-per-server secrets that the desktop Settings and `lifefs secrets set` write. Neither is
//! ever read back to a caller; callers see only a [`SecretState`].

use crate::SettingsError;
use crate::secret::{SecretKind, SecretSlot, SecretValue};

/// The longest key accepted. Provider keys are under 200 bytes.
const MAX_KEY_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiKey {
    /// Deepgram's key, for `transcription.provider` and the desktop's speech proxy.
    Transcription,
    /// The key for `llm.provider` `anthropic` or `openai-compatible`.
    Llm,
}

impl ApiKey {
    pub const ALL: &'static [Self] = &[Self::Transcription, Self::Llm];

    #[must_use]
    pub const fn slot(self) -> SecretSlot {
        match self {
            Self::Transcription => SecretSlot::TranscriptionApiKey,
            Self::Llm => SecretSlot::LlmApiKey,
        }
    }

    #[must_use]
    pub const fn kind(self) -> SecretKind {
        match self {
            Self::Transcription => SecretKind::TranscriptionApiKey,
            Self::Llm => SecretKind::LlmApiKey,
        }
    }

    /// Checks a key as typed or pasted. Surrounding whitespace goes; a key with whitespace or a
    /// control character inside is refused, since it would break the request header it rides
    /// in. The error names the key, never the text.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` for a blank key, a key over 4096 bytes, or one with whitespace
    /// or a control character inside.
    pub fn entry(self, text: &str) -> Result<SecretValue, SettingsError> {
        let invalid = |reason: &str| SettingsError::Invalid {
            field: self.kind().as_str().to_owned(),
            reason: reason.to_owned(),
        };
        let key = text.trim();
        if key.is_empty() {
            return Err(invalid("must not be blank; clear it instead"));
        }
        if key.len() > MAX_KEY_BYTES {
            return Err(invalid("is over 4096 bytes"));
        }
        if key
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(invalid(
                "has a space, line break or control character inside; paste the key alone",
            ));
        }
        Ok(SecretValue::new(key.to_owned()))
    }
}

/// Whether a one-per-server secret is stored. Never carries the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretState {
    Set,
    NotSet,
    /// A row is stored but does not open with this key file. Setting it again replaces it.
    Unreadable,
}
