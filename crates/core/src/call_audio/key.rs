//! The call key: the name the audio and the caption source share for one call.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::Platform;

const MAX_CALL_KEY_LEN: usize = 128;

/// The name the audio and the caption source share for one call: the Meet code, such as
/// `abc-defg-hij`, or the huddle id, such as `20261119T101500.123Z`. It is one path component and
/// holds no `:`, so a call folder name and an `external_id` can carry it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct CallKey(String);

/// A call key text that breaks the format rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "call_key {found:?} is not valid: use 1 to {MAX_CALL_KEY_LEN} characters from a-z, A-Z, \
     0-9, '-', '_' and '.', and do not start with '.'"
)]
pub struct CallKeyError {
    pub found: String,
}

impl CallKey {
    /// # Errors
    /// Returns [`CallKeyError`] for an empty or over-long text, one that starts with '.', or
    /// one with a character outside a-z, A-Z, 0-9, '-', '_' and '.'.
    pub fn parse(raw: &str) -> Result<Self, CallKeyError> {
        let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
        if raw.is_empty()
            || raw.len() > MAX_CALL_KEY_LEN
            || raw.starts_with('.')
            || !raw.bytes().all(is_allowed)
        {
            return Err(CallKeyError {
                found: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The call app the key names. A Meet code is three, four and three lowercase letters, such
    /// as `abc-defg-hij`; every other key is a huddle id.
    #[must_use]
    pub fn platform(&self) -> Platform {
        let parts: Vec<&str> = self.0.split('-').collect();
        let is_meet_code = parts.iter().map(|part| part.len()).eq([3, 4, 3])
            && parts
                .iter()
                .all(|part| part.bytes().all(|byte| byte.is_ascii_lowercase()));
        if is_meet_code {
            Platform::Meet
        } else {
            Platform::Slack
        }
    }
}

impl std::fmt::Display for CallKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::str::FromStr for CallKey {
    type Err = CallKeyError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

impl<'de> Deserialize<'de> for CallKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}
