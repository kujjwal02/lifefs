use std::path::Path;

use serde::Serialize;
use ts_rs::TS;

use crate::message::Appearance;

const SETTINGS_FILE: &str = "settings.json";

/// The key of the Meet caption box switch in the desktop's settings file.
const HIDE_CAPTIONS_KEY: &str = "meet_hide_captions";

/// The desktop settings the extension acts on, as the tab reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct MeetSettings {
    /// The tab hides Meet's caption box during a call, so the box covers no shared screen.
    pub hide_captions: bool,
}

/// The desktop's `appearance` setting. It is `System` when the file, the key or the value is
/// missing, so a first run and a broken file both follow the OS.
#[must_use]
pub fn read_appearance(data_dir: &Path) -> Appearance {
    read_key(data_dir, "appearance").unwrap_or(Appearance::System)
}

/// The settings the extension acts on. The caption box is hidden when the file, the key or the
/// value is missing, which is what a tab does before it hears from the host.
#[must_use]
pub fn read_meet_settings(data_dir: &Path) -> MeetSettings {
    MeetSettings {
        hide_captions: read_key(data_dir, HIDE_CAPTIONS_KEY).unwrap_or(true),
    }
}

/// The settings to send on an open port: those on disk, when they differ from `sent`. A switch
/// in the desktop's Settings then reaches an open call within a second. The worker stores them, so
/// they hold while the host is away.
/// Behaviour from meeting-capture `crates/app/src/browser_calls.rs:826-835,1600` at 9ea7e3a.
#[must_use]
pub fn changed_meet_settings(data_dir: &Path, sent: Option<MeetSettings>) -> Option<MeetSettings> {
    let on_disk = read_meet_settings(data_dir);
    (sent != Some(on_disk)).then_some(on_disk)
}

fn read_key<T: serde::de::DeserializeOwned>(data_dir: &Path, key: &str) -> Option<T> {
    let text = std::fs::read_to_string(data_dir.join(SETTINGS_FILE)).ok()?;
    let document = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    serde_json::from_value(document.get(key)?.clone()).ok()
}
