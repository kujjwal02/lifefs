//! Which settings fields a lifefs settings command wrote (decision 100). The import merge keeps a
//! field lifefs set, even one that holds its default, and fills a field lifefs never set. The
//! store keeps the markers beside the document, by `SettingsField::as_str`.
//!
//! A command marks a field when it changes the field's value, and `ChangeLlmEndpoint` and
//! `ChangeGoogleClient` also mark the field they name when its value stays: the owner chose it.
//! An import marks nothing. A marker is never removed.

use std::collections::BTreeSet;
use std::str::FromStr;

use crate::SettingsError;
use crate::command::SettingsCommand;
use crate::document::Settings;
use crate::import_merge::endpoint;

/// One merge unit of the settings document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingsField {
    MyName,
    VaultDir,
    TimeZone,
    GoogleClientId,
    GoogleAccounts,
    LlmEndpoint,
    LlmGlossary,
    Transcription,
    DriveAccount,
    DriveRootFolder,
    SlackMinHuddleSeconds,
}

impl SettingsField {
    const ALL: &'static [Self] = &[
        Self::MyName,
        Self::VaultDir,
        Self::TimeZone,
        Self::GoogleClientId,
        Self::GoogleAccounts,
        Self::LlmEndpoint,
        Self::LlmGlossary,
        Self::Transcription,
        Self::DriveAccount,
        Self::DriveRootFolder,
        Self::SlackMinHuddleSeconds,
    ];

    /// The dotted document path. `llm` and `transcription` name a group of fields.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MyName => "my_name",
            Self::VaultDir => "vault_dir",
            Self::TimeZone => "time_zone",
            Self::GoogleClientId => "google.client_id",
            Self::GoogleAccounts => "google.accounts",
            Self::LlmEndpoint => "llm",
            Self::LlmGlossary => "llm.glossary",
            Self::Transcription => "transcription",
            Self::DriveAccount => "drive.account",
            Self::DriveRootFolder => "drive.root_folder",
            Self::SlackMinHuddleSeconds => "slack.min_huddle_seconds",
        }
    }

    fn differs(self, before: &Settings, after: &Settings) -> bool {
        match self {
            Self::MyName => before.my_name != after.my_name,
            Self::VaultDir => before.vault_dir != after.vault_dir,
            Self::TimeZone => before.time_zone != after.time_zone,
            Self::GoogleClientId => before.google.client_id != after.google.client_id,
            Self::GoogleAccounts => before.google.accounts != after.google.accounts,
            Self::LlmEndpoint => endpoint(&before.llm) != endpoint(&after.llm),
            Self::LlmGlossary => before.llm.glossary != after.llm.glossary,
            Self::Transcription => before.transcription != after.transcription,
            Self::DriveAccount => before.drive.account != after.drive.account,
            Self::DriveRootFolder => before.drive.root_folder != after.drive.root_folder,
            Self::SlackMinHuddleSeconds => {
                before.slack.min_huddle_seconds != after.slack.min_huddle_seconds
            }
        }
    }
}

impl FromStr for SettingsField {
    type Err = SettingsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|field| field.as_str() == text)
            .ok_or_else(|| SettingsError::Invalid {
                field: "settings.set_fields".to_owned(),
                reason: format!(
                    "{text:?} is not a settings field; valid options: {}",
                    Self::ALL
                        .iter()
                        .map(|field| field.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })
    }
}

impl SettingsCommand {
    /// The field the command names on its own, which it writes even to the value it holds.
    pub(crate) const fn named_field(&self) -> Option<SettingsField> {
        match self {
            Self::ChangeLlmEndpoint { .. } => Some(SettingsField::LlmEndpoint),
            Self::ChangeGoogleClient { .. } => Some(SettingsField::GoogleClientId),
            Self::Save(_) | Self::QueueMissingExtractions => None,
        }
    }
}

/// The fields a lifefs settings command wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SetFields(BTreeSet<SettingsField>);

impl SetFields {
    /// The stored markers.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming `settings.set_fields` for a name that is no field.
    pub(crate) fn parse(names: &[String]) -> Result<Self, SettingsError> {
        names
            .iter()
            .map(|name| name.parse())
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// The stored form, in field order.
    pub(crate) fn names(&self) -> Vec<&'static str> {
        self.0.iter().map(|field| field.as_str()).collect()
    }

    pub(crate) fn contains(&self, field: SettingsField) -> bool {
        self.0.contains(&field)
    }

    /// These markers, the field a command named, and every field the command changed going from
    /// `before` to `after`.
    pub(crate) fn with_written(
        &self,
        named: Option<SettingsField>,
        before: &Settings,
        after: &Settings,
    ) -> Self {
        let mut marked = self.0.clone();
        marked.extend(named);
        marked.extend(
            SettingsField::ALL
                .iter()
                .copied()
                .filter(|field| field.differs(before, after)),
        );
        Self(marked)
    }
}
