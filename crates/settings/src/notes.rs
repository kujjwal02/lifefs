//! Where meeting notes go: the notes folder and the file name pattern. The projector writes there.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SettingsError;

/// The folder under the home folder that holds notes until the user picks another (P2-9).
pub const DEFAULT_NOTES_FOLDER: &str = "Documents/lifefs/Meetings";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct NotesSettings {
    /// An absolute path on the server. Absent: `~/Documents/lifefs/Meetings`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    pub file_name: NoteFileName,
}

/// How a note's path under the notes folder is built. One pattern today, mc's, so notes copied
/// from meeting-capture need no rename (E3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum NoteFileName {
    #[default]
    #[serde(rename = "YYYY/MM/yyyy-mm-dd-hhmm-<title>.md")]
    YearMonthDatedTitle,
}

impl NoteFileName {
    #[must_use]
    pub const fn pattern(self) -> &'static str {
        match self {
            Self::YearMonthDatedTitle => "YYYY/MM/yyyy-mm-dd-hhmm-<title>.md",
        }
    }
}

impl NotesSettings {
    /// The folder notes go into, with `home` filling in the default.
    #[must_use]
    pub fn folder_or_default(&self, home: &Path) -> PathBuf {
        self.folder
            .clone()
            .unwrap_or_else(|| home.join(DEFAULT_NOTES_FOLDER))
    }

    pub(crate) fn validate(&self) -> Result<(), SettingsError> {
        if let Some(folder) = &self.folder
            && !folder.is_absolute()
        {
            return Err(SettingsError::Invalid {
                field: "notes.folder".to_owned(),
                reason: "must be an absolute path".to_owned(),
            });
        }
        Ok(())
    }
}
