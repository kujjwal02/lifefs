//! The extension folder Chrome loads unpacked, as the host finds it on disk. The app keeps the
//! folder in its data folder and stamps the manifest with its version. Chrome reads new files only
//! on a reload, so the host names the folder's version in `welcome` and the extension reloads
//! itself when that differs from the version it runs.
//! Behaviour from meeting-capture `crates/app/src/meet_extension.rs:73-75` at 9ea7e3a.

use std::path::Path;

/// The folder inside the data folder that holds the unpacked extension.
pub const EXTENSION_FOLDER: &str = "extension";

const MANIFEST_FILE: &str = "manifest.json";

/// The `version` in the folder's manifest. `None` when the data folder holds no extension (it
/// loads from a source checkout) or its manifest does not read, and then the extension never
/// reloads itself.
#[must_use]
pub fn folder_version(data_dir: &Path) -> Option<String> {
    let manifest = data_dir.join(EXTENSION_FOLDER).join(MANIFEST_FILE);
    let text = std::fs::read_to_string(manifest).ok()?;
    let document = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    Some(document.get("version")?.as_str()?.to_owned())
}
