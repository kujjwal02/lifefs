//! The API keys the owner types in. Each is a one-per-server secret that the desktop Settings
//! and `lifefs secrets set` write. None is ever read back to a caller; callers see only a
//! [`SecretState`].

use crate::SettingsError;
use crate::secret::{SecretKind, SecretSlot, SecretValue};

/// The longest key accepted. Provider keys are under 200 bytes.
const MAX_KEY_BYTES: usize = 4096;

/// Each key's wire name is its secret kind's name, `SecretKind::as_str`, alone: serde, the
/// `OpenAPI` enum, a refusal's options and the CLI's value name all read [`ApiKey::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, strum::VariantArray)]
#[serde(try_from = "String")]
pub enum ApiKey {
    /// Deepgram's key, for `transcription.provider` and the desktop's speech proxy.
    Transcription,
}

impl TryFrom<String> for ApiKey {
    type Error = SettingsError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        <Self as strum::VariantArray>::VARIANTS
            .iter()
            .copied()
            .find(|key| key.as_str() == text)
            .ok_or_else(|| SettingsError::Invalid {
                field: "api_key".to_owned(),
                reason: format!(
                    "{text:?} is not an API key; valid options: {}",
                    Self::names().join(", ")
                ),
            })
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::PartialSchema for ApiKey {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::Schema> {
        utoipa::openapi::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::String)
            .enum_values(Some(Self::names()))
            .build()
            .into()
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::ToSchema for ApiKey {}

impl ApiKey {
    /// The wire name: the secret kind's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.kind().as_str()
    }

    /// Every key's wire name.
    #[must_use]
    pub fn names() -> Vec<&'static str> {
        <Self as strum::VariantArray>::VARIANTS
            .iter()
            .map(|key| key.as_str())
            .collect()
    }

    pub(crate) const fn slot(self) -> SecretSlot {
        match self {
            Self::Transcription => SecretSlot::TranscriptionApiKey,
        }
    }

    pub(crate) const fn kind(self) -> SecretKind {
        match self {
            Self::Transcription => SecretKind::TranscriptionApiKey,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema), schema(as = ApiKeyState))]
pub enum SecretState {
    Set,
    NotSet,
    /// A row is stored but does not open with this key file. Setting it again replaces it.
    Unreadable,
}
