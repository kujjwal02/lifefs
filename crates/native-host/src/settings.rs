//! The desktop settings the host passes on, read through `lifefs-settings`, which owns the file,
//! its keys and their defaults. The read is all or nothing: a missing file, a value that does not
//! parse, or a key this build does not know (a file a newer app wrote) gives the defaults for
//! every key. A first run and a broken file then follow the OS theme, hide Meet's caption box and
//! show times in UTC. A cached `time_zone` this Mac's zone database refuses is not a broken file:
//! the host sends UTC for it and every other key as read. The desktop logs that refusal.
//! The port's reader warns once when the file stops reading, and again after it read once more.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lifefs_settings::{DesktopSettings, SettingsError};
use serde::Serialize;
use ts_rs::TS;

use crate::message::Appearance;

/// The desktop settings the extension acts on, as the tab reads them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct MeetSettings {
    /// The tab hides Meet's caption box during a call, so the box covers no shared screen.
    pub hide_captions: bool,
    /// The zone the popup shows times in: the server's, as the desktop cached it
    /// (decision 127). "UTC" until the desktop first read the server's settings.
    pub time_zone: ZoneName,
}

/// An IANA zone name the host's zone database knows. The worker checks it again against
/// Chrome's, which can lack a zone the Mac knows.
// A newtype struct serializes as its string, and ts-rs writes it as `type ZoneName = string`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ZoneName(String);

/// How the last read of the settings file went, so a file that stays broken is logged once and
/// not once a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastRead {
    Read,
    Unreadable,
}

/// What the file looked like when it was parsed. A write changes the modified time or the size,
/// so an unchanged stamp means the parsed settings are still current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    size_bytes: u64,
}

/// The settings a parse of the file gave, with the stamp the file had before that parse. The stamp
/// comes first so a write during the parse shows as a change at the next read.
struct ParsedFile {
    stamp: FileStamp,
    settings: DesktopSettings,
}

/// One port's reads of the desktop settings.
pub struct SettingsReader {
    file: PathBuf,
    last_read: LastRead,
    parsed: Option<ParsedFile>,
}

impl SettingsReader {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: DesktopSettings::file_in(data_dir),
            last_read: LastRead::Read,
            parsed: None,
        }
    }

    /// The desktop's `appearance` setting.
    pub fn appearance(&mut self) -> Appearance {
        match self.read().appearance {
            lifefs_settings::Appearance::System => Appearance::System,
            lifefs_settings::Appearance::Light => Appearance::Light,
            lifefs_settings::Appearance::Dark => Appearance::Dark,
        }
    }

    /// The settings the extension acts on.
    pub fn meet_settings(&mut self) -> MeetSettings {
        let settings = self.read();
        MeetSettings {
            hide_captions: settings.meet_hide_captions,
            time_zone: ZoneName(settings.time_zone.shown().name().to_owned()),
        }
    }

    /// The settings to send on an open port: those on disk, when they differ from `sent`. A
    /// switch in the desktop's Settings, or a new server zone, then reaches an open call within a
    /// second. The worker
    /// stores them, so they hold while the host is away.
    /// Behaviour from meeting-capture `crates/app/src/browser_calls.rs:826-835,1600` at 9ea7e3a.
    pub fn changed_meet_settings(&mut self, sent: &MeetSettings) -> Option<MeetSettings> {
        let on_disk = self.meet_settings();
        (*sent != on_disk).then_some(on_disk)
    }

    // The host reads once a second for the life of the Chrome profile, so a stat replaces the
    // read and parse while the file is unchanged. A file that cannot be stamped (missing) is read
    // each time: the open fails fast and the defaults need no cache.
    fn read(&mut self) -> DesktopSettings {
        let stamp = stamp_of(&self.file);
        if let (Some(stamp), Some(parsed)) = (stamp, &self.parsed)
            && parsed.stamp == stamp
        {
            return parsed.settings.clone();
        }
        let settings = match DesktopSettings::load(&self.file) {
            Ok(settings) => {
                self.last_read = LastRead::Read;
                settings
            }
            Err(error) => {
                if self.last_read == LastRead::Read {
                    log_unreadable(&error);
                }
                self.last_read = LastRead::Unreadable;
                DesktopSettings::default()
            }
        };
        // A broken file is cached too, so it is not parsed again each second until it changes.
        self.parsed = stamp.map(|stamp| ParsedFile {
            stamp,
            settings: settings.clone(),
        });
        settings
    }
}

fn stamp_of(file: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(file).ok()?;
    Some(FileStamp {
        modified: metadata.modified().ok()?,
        size_bytes: metadata.len(),
    })
}

/// The error's text can quote a value from the file, so only its kind is logged.
fn log_unreadable(error: &SettingsError) {
    tracing::warn!(
        error.kind = "native_host.settings_unreadable",
        error.type = error_code(error),
        "the desktop settings file did not read, so the host sends the default settings"
    );
}

const fn error_code(error: &SettingsError) -> &'static str {
    match error {
        SettingsError::Invalid { .. } => "invalid",
        SettingsError::DesktopFile { .. } => "desktop_file",
        // `DesktopSettings::load` returns neither of these; they belong to the other stores.
        SettingsError::KeyFile { .. }
        | SettingsError::KeyFileMode { .. }
        | SettingsError::Seal { .. }
        | SettingsError::Open { .. }
        | SettingsError::StaleWrite
        | SettingsError::McFile { .. }
        | SettingsError::Repository(_) => "other",
    }
}
