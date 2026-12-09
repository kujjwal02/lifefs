//! Settings that belong to one Mac, not to the server: the theme, the notifications, the
//! language of the calls this Mac records, how long their media stays on this Mac and which
//! server the app talks to, plus the server's time zone, cached. The desktop app writes them to a
//! file in its data folder. The native messaging host reads the same file to tell the extension
//! popup the theme and the time zone, so it works while the server is down. The job host reads
//! it for the call language.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;

use serde::{Deserialize, Serialize};

use crate::{CachedZone, CallLanguage, MediaRetention, ServerChoice, ServerZone, SettingsError};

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
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is one independent Settings switch, not a hidden state"
)]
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
    /// Off by default. On: once the retention period has passed after a call that Drive holds
    /// no copy of, the server marks its video due for purge, and the desktop deletes `call.mp4`
    /// and keeps the WAV stems (decision 112). The purge pass sends it in each
    /// `POST /media/purge-due`. A call with a verified Drive copy is purged as before, stems
    /// included.
    pub media_video_purge_without_drive_copy: bool,
    /// On by default: the Meet extension hides Meet's own caption box while lifefs reads the
    /// captions. The native host reads it once a second and sends a change to the extension.
    pub meet_hide_captions: bool,
    /// On by default: the huddle reader opens a huddle's Captions tab when the huddle starts.
    /// It needs the Accessibility permission and Slack's own "turn on captions" preference. The
    /// reader reads it before each poll, so a change reaches the next huddle.
    pub slack_auto_start_captions: bool,
    /// Read at launch; a change takes effect at the next one.
    pub server: ServerChoice,
    /// The server's `time_zone_in_effect`, cached by the desktop at each server poll. The menu,
    /// the app's windows and, through the native host, the Meet popup show times in it, also
    /// while the server is down (decision 127). UTC until the first read. A name this Mac's zone
    /// database refuses reads as UTC and leaves every other key loaded.
    pub time_zone: CachedZone,
    // A file a Mac saved while the purge erased old call logs names the old app's data folder.
    // lifefs no longer touches that folder (decision 103); the key is read and dropped, so the
    // next save leaves it out.
    #[serde(rename = "meeting_capture_folder", skip_serializing)]
    _meeting_capture_folder: Option<DroppedKey>,
}

/// A settings key the file may hold and nothing reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DroppedKey;

impl<'de> Deserialize<'de> for DroppedKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(deserializer).map(|_| Self)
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
            media_video_purge_without_drive_copy: false,
            meet_hide_captions: true,
            slack_auto_start_captions: true,
            server: ServerChoice::Local,
            time_zone: CachedZone::Known(ServerZone::utc()),
            _meeting_capture_folder: None,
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
