//! Imported settings merged into the stored ones, field by field (decision 100): an imported value
//! fills a field lifefs has not set, and a field lifefs has set stays. A field is unset while it
//! holds its default: the import is a one-time cutover step onto a fresh lifefs, so a default
//! is one nobody chose. Later imports are unsupported. Fields that only make sense together merge as one: the LLM endpoint
//! (`provider`, `model`, `base_url`, `effort`, `claude_config_dir`) and the transcription service.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::document::{
    DriveSettings, Effort, GoogleSettings, LlmProvider, LlmSettings, Settings, SlackSettings,
};

/// One merge unit of the settings document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingsField {
    MyName,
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
    /// The dotted document path. `llm` and `transcription` name a group of fields.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MyName => "my_name",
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
}

/// What the import did to one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldImport {
    /// lifefs had not set it; the imported value is stored now.
    Filled,
    /// lifefs had set it to another value; that value stays.
    Kept,
    /// The stored value equals the imported one.
    Same,
    /// The import does not set it.
    NotImported,
}

/// What importing settings did, field by field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsImport {
    fields: BTreeMap<SettingsField, FieldImport>,
}

impl SettingsImport {
    /// The fields the import left as `outcome`, in document order.
    pub fn fields(&self, outcome: FieldImport) -> impl Iterator<Item = SettingsField> + '_ {
        self.fields
            .iter()
            .filter(move |(_, done)| **done == outcome)
            .map(|(field, _)| *field)
    }

    pub(crate) fn has_filled(&self) -> bool {
        self.fields(FieldImport::Filled).next().is_some()
    }
}

type LlmEndpoint = (
    Option<LlmProvider>,
    Option<String>,
    Option<String>,
    Option<Effort>,
    Option<PathBuf>,
);

fn endpoint(llm: &LlmSettings) -> LlmEndpoint {
    (
        llm.provider,
        llm.model.clone(),
        llm.base_url.clone(),
        llm.effort,
        llm.claude_config_dir.clone(),
    )
}

/// `stored` with every unset field `imported` sets, and what happened to each field.
pub(crate) fn merge(stored: &Settings, imported: &Settings) -> (Settings, SettingsImport) {
    // Every field is named, so a new settings field fails to compile until it has a merge rule.
    // mc has no notes or media settings.
    let Settings {
        my_name,
        time_zone,
        notes: _,
        google: GoogleSettings {
            client_id,
            accounts,
        },
        llm,
        transcription,
        drive: DriveSettings {
            account,
            root_folder,
        },
        slack: SlackSettings { min_huddle_seconds },
        media: _,
    } = imported;
    let mut merge = Merge {
        merged: stored.clone(),
        fields: BTreeMap::new(),
    };
    merge.fill(SettingsField::MyName, my_name, |s| &mut s.my_name);
    merge.fill(SettingsField::TimeZone, time_zone, |s| &mut s.time_zone);
    merge.fill(SettingsField::GoogleClientId, client_id, |s| {
        &mut s.google.client_id
    });
    merge.fill(SettingsField::GoogleAccounts, accounts, |s| {
        &mut s.google.accounts
    });
    merge.fill_llm(llm);
    merge.fill(SettingsField::Transcription, transcription, |s| {
        &mut s.transcription
    });
    merge.fill(SettingsField::DriveAccount, account, |s| {
        &mut s.drive.account
    });
    merge.fill(SettingsField::DriveRootFolder, root_folder, |s| {
        &mut s.drive.root_folder
    });
    merge.fill(
        SettingsField::SlackMinHuddleSeconds,
        min_huddle_seconds,
        |s| &mut s.slack.min_huddle_seconds,
    );
    (
        merge.merged,
        SettingsImport {
            fields: merge.fields,
        },
    )
}

struct Merge {
    merged: Settings,
    fields: BTreeMap<SettingsField, FieldImport>,
}

impl Merge {
    fn fill<T: Clone + PartialEq>(
        &mut self,
        field: SettingsField,
        imported: &T,
        at: fn(&mut Settings) -> &mut T,
    ) {
        let unset = at(&mut Settings::default()).clone();
        let outcome = fill(at(&mut self.merged), imported, &unset);
        self.fields.insert(field, outcome);
    }

    fn fill_llm(&mut self, imported: &LlmSettings) {
        let LlmSettings {
            provider: _,
            model: _,
            base_url: _,
            effort: _,
            claude_config_dir: _,
            glossary,
        } = imported;
        let mut stored = endpoint(&self.merged.llm);
        let outcome = fill(
            &mut stored,
            &endpoint(imported),
            &endpoint(&LlmSettings::default()),
        );
        self.fields.insert(SettingsField::LlmEndpoint, outcome);
        let llm = &mut self.merged.llm;
        (
            llm.provider,
            llm.model,
            llm.base_url,
            llm.effort,
            llm.claude_config_dir,
        ) = stored;
        self.fill(SettingsField::LlmGlossary, glossary, |s| {
            &mut s.llm.glossary
        });
    }
}

fn fill<T: Clone + PartialEq>(stored: &mut T, imported: &T, unset: &T) -> FieldImport {
    if imported == unset {
        FieldImport::NotImported
    } else if stored == imported {
        FieldImport::Same
    } else if stored == unset {
        imported.clone_into(stored);
        FieldImport::Filled
    } else {
        FieldImport::Kept
    }
}
