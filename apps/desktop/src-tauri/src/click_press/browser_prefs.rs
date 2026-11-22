//! The key a Chromium browser binds to an extension command, read from each profile's
//! `Preferences` file. Chrome keeps the bindings under `extensions.commands`, keyed
//! `<platform>:<accelerator>`, with the extension id and command name in the value. The user can
//! change or clear the key in `chrome://extensions/shortcuts`, so it is read at each press.

use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::native_manifest::CHROMIUM_BROWSERS;

const PREFERENCES_FILE: &str = "Preferences";
/// Chrome's platform prefix on a Mac binding.
const MAC_BINDING_PREFIX: &str = "mac:";

/// The browser's config folder: the `--user-data-dir` it was started with, else its default one.
/// `None` for an app that is no browser this presser knows. Only a known browser gets a key: the
/// pid comes from the outbox, which any process of the user can write.
pub(super) fn config_dir(bundle_id: &str, user_data_dir: Option<PathBuf>) -> Option<PathBuf> {
    let browser = CHROMIUM_BROWSERS
        .iter()
        .find(|browser| browser.bundle_id == bundle_id)?;
    user_data_dir.or_else(|| BaseDirs::new().map(|dirs| dirs.data_dir().join(browser.config_dir)))
}

/// The distinct keys the browser's profiles bind to `command` of `extension_id`, such as
/// `Command+Shift+U`. A profile without the extension, or whose file does not read, adds none.
pub(super) fn bound_shortcuts(config_dir: &Path, extension_id: &str, command: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(config_dir) else {
        return Vec::new();
    };
    let mut shortcuts: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join(PREFERENCES_FILE)) else {
            continue;
        };
        let Ok(preferences) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(bindings) = preferences
            .pointer("/extensions/commands")
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        for (key, binding) in bindings {
            let is_ours = binding.get("extension").and_then(serde_json::Value::as_str)
                == Some(extension_id)
                && binding
                    .get("command_name")
                    .and_then(serde_json::Value::as_str)
                    == Some(command);
            if let Some(accelerator) = key.strip_prefix(MAC_BINDING_PREFIX)
                && is_ours
                && !shortcuts.iter().any(|known| known == accelerator)
            {
                shortcuts.push(accelerator.to_owned());
            }
        }
    }
    shortcuts
}
