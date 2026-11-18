//! The native messaging host manifest, which tells each Chromium browser to start this binary for
//! `app.lifefs.host`. Lifted from mc (`native-host/src/manifest.rs`, 0.14.0), macOS only: lifefs
//! ships no Windows build.

use std::io;
use std::path::{Path, PathBuf};

/// The host name the extension connects to. At merge both constants come from
/// `lifefs_native_host`.
pub const HOST_NAME: &str = "app.lifefs.host";
/// The only origin allowed to start the host. The `key` in the extension's manifest pins the id.
pub const EXTENSION_ORIGIN: &str = "chrome-extension://pbpjeihgfeefjehjnjknnefomhkblcfk/";

const MANIFEST_FILE_NAME: &str = "app.lifefs.host.json";

// Config folders under ~/Library/Application Support.
const BROWSER_CONFIG_DIRS: [&str; 6] = [
    "Google/Chrome",
    "Google/Chrome Beta",
    "Google/Chrome Canary",
    "Chromium",
    "BraveSoftware/Brave-Browser",
    "Microsoft Edge",
];

fn manifest_json(executable: &Path) -> io::Result<String> {
    serde_json::to_string_pretty(&serde_json::json!({
        "name": HOST_NAME,
        "description": "lifefs: receives the Meet extension's call events",
        "path": executable,
        "type": "stdio",
        "allowed_origins": [EXTENSION_ORIGIN],
    }))
    .map_err(io::Error::other)
}

/// Writes the manifest for each installed browser, with this binary as the host. A browser whose
/// config folder is missing is skipped. Returns how many browsers were told.
///
/// # Errors
///
/// When the OS reports no home folder or this binary's path is unknown. A failed write for one
/// browser is logged and the rest still get theirs.
pub fn install() -> io::Result<usize> {
    let executable = std::env::current_exe()?;
    let base = directories::BaseDirs::new()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
    let manifest = manifest_json(&executable)?;
    let mut installed = 0;
    for config_dir in BROWSER_CONFIG_DIRS {
        let config_dir = base.data_dir().join(config_dir);
        if !config_dir.is_dir() {
            continue;
        }
        let path = config_dir
            .join("NativeMessagingHosts")
            .join(MANIFEST_FILE_NAME);
        if write_manifest(&path, &manifest).is_ok() {
            installed += 1;
        } else {
            tracing::warn!(
                file.path = %path.display(),
                error.kind = "native_host.manifest_write_failed",
                "could not write the native messaging manifest"
            );
        }
    }
    Ok(installed)
}

// Through a temp file and a rename, so a browser starting now never reads half a manifest.
fn write_manifest(path: &Path, manifest: &str) -> io::Result<()> {
    let hosts_dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    std::fs::create_dir_all(&hosts_dir)?;
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, manifest)?;
    std::fs::rename(&partial, path)
}
