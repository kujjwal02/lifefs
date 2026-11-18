use std::path::Path;

use crate::message::Appearance;

const SETTINGS_FILE: &str = "settings.json";

/// The desktop's `appearance` setting. It is `System` when the file, the key or the value is
/// missing, so a first run and a broken file both follow the OS.
#[must_use]
pub fn read_appearance(data_dir: &Path) -> Appearance {
    let Ok(text) = std::fs::read_to_string(data_dir.join(SETTINGS_FILE)) else {
        return Appearance::System;
    };
    let Ok(document) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Appearance::System;
    };
    document
        .get("appearance")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or(Appearance::System)
}
