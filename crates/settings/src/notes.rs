//! Where meeting notes go: the notes folder and the file name pattern. The projector writes there.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SettingsError;

/// The folder under the home folder that holds notes until the user picks another (P2-9).
pub const DEFAULT_NOTES_FOLDER: &str = "Documents/lifefs/Meetings";

/// The folder under the notes folder that holds exports until the user picks another.
pub const DEFAULT_EXPORT_SUBFOLDER: &str = "exports";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct NotesSettings {
    /// An absolute path on the server. Absent: `~/Documents/lifefs/Meetings`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    pub file_name: NoteFileName,
    /// Where note exports go: an absolute path on the server. Absent: `exports` under the notes
    /// folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_folder: Option<PathBuf>,
}

/// How a note's path under the notes folder is built. One pattern today. lifefs's notes are its
/// own (decision 99): the pattern need not match the paths of meeting-capture's notes.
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

    /// The folder exports go into, with `notes_folder` filling in the default.
    #[must_use]
    pub fn export_folder_or_default(&self, notes_folder: &Path) -> PathBuf {
        self.export_folder
            .clone()
            .unwrap_or_else(|| notes_folder.join(DEFAULT_EXPORT_SUBFOLDER))
    }

    pub(crate) fn validate(&self) -> Result<(), SettingsError> {
        for (field, folder) in [
            ("notes.folder", &self.folder),
            ("notes.export_folder", &self.export_folder),
        ] {
            if let Some(folder) = folder
                && !folder.is_absolute()
            {
                return Err(SettingsError::Invalid {
                    field: field.to_owned(),
                    reason: "must be an absolute path".to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Checks that a folder the user chose exists. It reads the disk, so `validate` (which also
    /// runs when settings load) cannot hold it: a folder on a drive that is unplugged must not
    /// stop the server from starting. Only a save that chooses the folder calls this. An unset folder is left to the
    /// projector, which creates the default one.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming `notes.folder` when the chosen folder is not a directory.
    pub(crate) fn ensure_folder_exists(&self) -> Result<(), SettingsError> {
        match &self.folder {
            Some(folder) if !folder.is_dir() => Err(SettingsError::Invalid {
                field: "notes.folder".to_owned(),
                reason: format!("{} is not an existing folder", folder.display()),
            }),
            Some(_) | None => Ok(()),
        }
    }
}
