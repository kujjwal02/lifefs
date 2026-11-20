//! Settings that belong to one Mac, not to the server: the theme, the notifications, the
//! language of the calls this Mac records, how long their media stays on this Mac and where the
//! old meeting-capture app kept its data. The
//! desktop app writes them to a file in its data folder. The native messaging host reads the same file to tell the extension popup the theme,
//! so it works while the server is down. The job host reads it for the call language.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{CallLanguage, MediaRetention, SettingsError};

const FILE_NAME: &str = "settings.json";

/// The app's theme. `System` follows macOS and changes with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DesktopSettings {
    pub appearance: Appearance,
    /// A notification fires when a note is written. Clicking it opens the tray on the note.
    pub notify_note_ready: bool,
    /// A notification fires when a calendar event starts and no recording of it runs.
    pub remind_calendar_events: bool,
    /// The language of this Mac's calls. The job host reads it when a call's job starts.
    pub call_language: CallLanguage,
    /// How long a call's media stays on this Mac (decision 84). The server marks records due
    /// for purge with the number the desktop's purge pass sends in each `POST /media/purge-due`.
    pub media_retention_days: MediaRetention,
    /// The old meeting-capture app's data folder, which holds its `browser-calls` and `huddles`
    /// logs. The media purge deletes a purged imported meeting's log from it (decision 96).
    /// Absent when this Mac never ran that app; no default is guessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meeting_capture_folder: Option<MeetingCaptureFolder>,
}

/// An absolute folder path, checked when the settings file is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct MeetingCaptureFolder(PathBuf);

impl MeetingCaptureFolder {
    /// # Errors
    ///
    /// The reason, when `path` is not absolute.
    pub fn new(path: PathBuf) -> Result<Self, &'static str> {
        if path.is_absolute() {
            Ok(Self(path))
        } else {
            Err("must be an absolute path")
        }
    }

    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl<'de> Deserialize<'de> for MeetingCaptureFolder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(PathBuf::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            notify_note_ready: true,
            remind_calendar_events: false,
            call_language: CallLanguage::English,
            media_retention_days: MediaRetention::DEFAULT,
            meeting_capture_folder: None,
        }
    }
}

impl DesktopSettings {
    /// The settings file inside the desktop app's data folder.
    #[must_use]
    pub fn file_in(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }

    /// Reads the file. A missing file gives the defaults, so a first run needs no file.
    ///
    /// # Errors
    ///
    /// `SettingsError::Invalid` naming the field when the file does not parse, and
    /// `SettingsError::DesktopFile` when it cannot be read.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(desktop_file(path, &error)),
        };
        serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_slice(&bytes)).map_err(
            |error| SettingsError::Invalid {
                field: error.path().to_string(),
                reason: error.into_inner().to_string(),
            },
        )
    }

    /// Writes the file through a temp file and a rename, so a reader never sees half of it.
    ///
    /// # Errors
    ///
    /// `SettingsError::DesktopFile` when the folder or the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let folder = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(folder).map_err(|error| desktop_file(path, &error))?;
        let text = serde_json::to_vec_pretty(self).map_err(|error| desktop_file(path, &error))?;
        let mut staged =
            tempfile::NamedTempFile::new_in(folder).map_err(|error| desktop_file(path, &error))?;
        staged
            .write_all(&text)
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|error| desktop_file(path, &error))?;
        staged
            .persist(path)
            .map_err(|error| desktop_file(path, &error.error))?;
        Ok(())
    }
}

fn desktop_file(path: &Path, error: &dyn std::error::Error) -> SettingsError {
    SettingsError::DesktopFile {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}
