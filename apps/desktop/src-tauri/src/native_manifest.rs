//! The native messaging host manifest, which tells each Chromium browser to start this binary for
//! `app.lifefs.host`. Lifted from mc (`native-host/src/manifest.rs`, 0.14.0), macOS only: lifefs
//! ships no Windows build.

use std::io;
use std::path::{Path, PathBuf};

use lifefs_native_host::{EXTENSION_ORIGIN, HOST_NAME};

// Chrome reads `<host name>.json`.
const MANIFEST_FILE_NAME: &str = "app.lifefs.host.json";

/// A Chromium browser the app writes the host manifest for.
pub struct ChromiumBrowser {
    /// Only the macOS click presser reads it, to find the browser it presses into.
    #[cfg(target_os = "macos")]
    pub bundle_id: &'static str,
    /// Its config folder under `~/Library/Application Support`.
    pub config_dir: &'static str,
}

/// The browsers that get the host manifest. The click presser presses only into these.
pub const CHROMIUM_BROWSERS: [ChromiumBrowser; 6] = [
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "com.google.Chrome",
        config_dir: "Google/Chrome",
    },
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "com.google.Chrome.beta",
        config_dir: "Google/Chrome Beta",
    },
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "com.google.Chrome.canary",
        config_dir: "Google/Chrome Canary",
    },
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "org.chromium.Chromium",
        config_dir: "Chromium",
    },
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "com.brave.Browser",
        config_dir: "BraveSoftware/Brave-Browser",
    },
    ChromiumBrowser {
        #[cfg(target_os = "macos")]
        bundle_id: "com.microsoft.edgemac",
        config_dir: "Microsoft Edge",
    },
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
    for browser in &CHROMIUM_BROWSERS {
        let config_dir = base.data_dir().join(browser.config_dir);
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

/// Writes the manifest, with this binary as the host, into one Chrome user data dir. Chrome
/// started with `--user-data-dir` reads the manifests in that folder, not in the default one, so
/// a dev build serves that Chrome only and the installed app keeps the default one.
///
/// # Errors
///
/// When this binary's path is unknown or the write fails.
pub fn write_native_manifest(user_data_dir: &Path) -> io::Result<()> {
    let manifest = manifest_json(&std::env::current_exe()?)?;
    write_manifest(
        &user_data_dir
            .join("NativeMessagingHosts")
            .join(MANIFEST_FILE_NAME),
        &manifest,
    )
}

// Through a temp file and a rename, so a browser starting now never reads half a manifest.
fn write_manifest(path: &Path, manifest: &str) -> io::Result<()> {
    let hosts_dir = path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    std::fs::create_dir_all(&hosts_dir)?;
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, manifest)?;
    std::fs::rename(&partial, path)
}
