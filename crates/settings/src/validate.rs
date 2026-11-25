//! The one entry check for a settings document. Serde rejects unknown fields and enum values with
//! the valid options; `validate` checks what serde cannot express.

use jiff::tz::TimeZone;

use crate::SettingsError;
use crate::document::{
    DriveSettings, GoogleSettings, LlmProvider, LlmSettings, Settings, TranscriptionSettings,
};

const GOOGLE_CLIENT_ID_SUFFIX: &str = ".apps.googleusercontent.com";

// Each entry costs prompt tokens on every call, and past about a hundred they stop helping.
const MAX_GLOSSARY_ENTRIES: usize = 100;

fn invalid(field: &str, reason: impl Into<String>) -> SettingsError {
    SettingsError::Invalid {
        field: field.to_owned(),
        reason: reason.into(),
    }
}

fn is_blank(value: Option<&String>) -> bool {
    value.is_some_and(|text| text.trim().is_empty())
}

impl Settings {
    /// Parses and validates a settings document from a request body or a stored row.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the dotted field path and the valid options.
    pub fn parse(document: serde_json::Value) -> Result<Self, SettingsError> {
        let settings: Self = serde_path_to_error::deserialize(document).map_err(|error| {
            let field = error.path().to_string();
            invalid(&field, error.into_inner().to_string())
        })?;
        settings.validate()?;
        Ok(settings)
    }

    /// Checks every field serde cannot check. Pure: it reads no file and no clock.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the first invalid field and what it accepts.
    pub fn validate(&self) -> Result<(), SettingsError> {
        if is_blank(self.my_name.as_ref()) {
            return Err(invalid("my_name", "must not be blank; remove it instead"));
        }
        if let Some(name) = &self.time_zone
            && TimeZone::get(name).is_err()
        {
            return Err(invalid(
                "time_zone",
                format!("{name:?} is not an IANA time zone such as \"Asia/Kolkata\""),
            ));
        }
        self.notes.validate()?;
        self.google.validate()?;
        self.llm.validate()?;
        self.transcription.validate()?;
        self.drive.validate()?;
        if self.media.archive_enabled && self.drive.account.is_none() {
            return Err(invalid(
                "media.archive_enabled",
                "needs drive.account: sign in to Drive before the archive is turned on",
            ));
        }
        Ok(())
    }
}

impl GoogleSettings {
    fn validate(&self) -> Result<(), SettingsError> {
        if let Some(client_id) = &self.client_id
            && !client_id.ends_with(GOOGLE_CLIENT_ID_SUFFIX)
        {
            return Err(invalid(
                "google.client_id",
                format!("must end in {GOOGLE_CLIENT_ID_SUFFIX:?}"),
            ));
        }
        for (index, email) in self.accounts.iter().enumerate() {
            let earlier = self.accounts.get(..index).unwrap_or_default();
            if !email.contains('@') || earlier.contains(email) {
                return Err(invalid(
                    "google.accounts",
                    format!("entry {index} is not an email address or is listed twice"),
                ));
            }
        }
        Ok(())
    }
}

impl LlmSettings {
    fn validate(&self) -> Result<(), SettingsError> {
        if is_blank(self.model.as_ref()) {
            return Err(invalid("llm.model", "must not be blank; remove it instead"));
        }
        if self.glossary.len() > MAX_GLOSSARY_ENTRIES
            || self.glossary.iter().any(|entry| entry.trim().is_empty())
        {
            return Err(invalid(
                "llm.glossary",
                format!("at most {MAX_GLOSSARY_ENTRIES} entries, none blank"),
            ));
        }
        let unused = |field: &str, provider: LlmProvider| {
            invalid(
                field,
                format!("provider {} does not use it; remove it", provider.as_str()),
            )
        };
        match self.provider {
            None => Ok(()),
            Some(provider @ (LlmProvider::Anthropic | LlmProvider::ClaudeCode)) => {
                if self.base_url.is_some() {
                    return Err(unused("llm.base_url", provider));
                }
                if provider == LlmProvider::Anthropic && self.effort.is_some() {
                    return Err(unused("llm.effort", provider));
                }
                if provider == LlmProvider::Anthropic && self.claude_config_dir.is_some() {
                    return Err(unused("llm.claude_config_dir", provider));
                }
                if self
                    .claude_config_dir
                    .as_ref()
                    .is_some_and(|folder| !folder.is_absolute())
                {
                    return Err(invalid("llm.claude_config_dir", "must be an absolute path"));
                }
                Ok(())
            }
            Some(provider @ LlmProvider::OpenaiCompatible) => {
                if self.effort.is_some() {
                    return Err(unused("llm.effort", provider));
                }
                if self.claude_config_dir.is_some() {
                    return Err(unused("llm.claude_config_dir", provider));
                }
                let Some(url) = &self.base_url else {
                    return Err(invalid("llm.base_url", "required for openai-compatible"));
                };
                if !is_allowed_base_url(url) {
                    return Err(invalid(
                        "llm.base_url",
                        "must be an https URL, or http on localhost, 127.0.0.1 or [::1]",
                    ));
                }
                if self.model.is_none() {
                    return Err(invalid("llm.model", "required for openai-compatible"));
                }
                Ok(())
            }
        }
    }
}

// The transcript and the API key travel in the request, so plain http is for a local server only.
fn is_allowed_base_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| match parsed.scheme() {
        "https" => true,
        "http" => matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    })
}

fn is_model_name(model: &str) -> bool {
    model.starts_with(|character: char| character.is_ascii_alphanumeric())
        && model.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '-'
                || character == '.'
        })
}

/// `multi`, or a BCP 47 tag of a 2- or 3-letter language and optional subtags.
fn is_language_code(language: &str) -> bool {
    if language == "multi" {
        return true;
    }
    let mut parts = language.split('-');
    let is_primary_valid = parts.next().is_some_and(|primary| {
        (2..=3).contains(&primary.len())
            && primary
                .chars()
                .all(|character| character.is_ascii_lowercase())
    });
    is_primary_valid
        && parts.all(|subtag| {
            (2..=8).contains(&subtag.len())
                && subtag
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
}

impl TranscriptionSettings {
    // Model and language go into the request's query, and a typo would fail every request.
    fn validate(&self) -> Result<(), SettingsError> {
        if let Some(model) = &self.model
            && !is_model_name(model)
        {
            return Err(invalid(
                "transcription.model",
                "must be a model name such as \"nova-3\": lowercase letters, digits, '.' and '-'",
            ));
        }
        if let Some(language) = &self.language
            && !is_language_code(language)
        {
            return Err(invalid(
                "transcription.language",
                "must be \"multi\" or a language code such as \"en\", \"hi\" or \"en-IN\"",
            ));
        }
        Ok(())
    }
}

impl DriveSettings {
    fn validate(&self) -> Result<(), SettingsError> {
        if let Some(email) = &self.account
            && !email.contains('@')
        {
            return Err(invalid("drive.account", "must be an email address"));
        }
        // Drive takes a '/' as part of one name, but the user would read it as a nested path.
        if self.root_folder.trim().is_empty() || self.root_folder.contains('/') {
            return Err(invalid(
                "drive.root_folder",
                "must be one folder name, not blank and without '/'",
            ));
        }
        Ok(())
    }
}
