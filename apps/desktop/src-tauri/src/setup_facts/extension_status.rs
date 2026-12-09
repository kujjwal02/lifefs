//! The Chrome extension as the app sees it: whether it reaches this Mac, from the last hello the
//! native host stored, and where the user gets it. The installed app loads it unpacked from the
//! copy `meet_extension` keeps in the data folder. A dev build loads it from the source checkout
//! the app was built from.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `AppHandle` by value"
)]

use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_native_host::ExtensionPresence;
use lifefs_native_host::message::{ExtensionBrowser, PROTOCOL_VERSION};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
use crate::log;
use crate::meet_extension::{self, Recopy};
use crate::uploads::SharedOutbox;

/// The extension checks in every 15 minutes with no call, and an open port moves the time on
/// every 5 minutes. 35 minutes is two missed check-ins and one late alarm: past it, Chrome is
/// closed, the extension is off or removed, or its host does not start.
const STALE_AFTER: SignedDuration = SignedDuration::from_mins(35);

/// The extension's source folder in the checkout this app was built from. Only a debug build
/// offers it: a release binary would carry the builder's home path, and the checkout may hold a
/// build for another protocol version. A release build offers the data folder's copy.
const SOURCE_FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../extension");
/// The build output Chrome loads, inside `SOURCE_FOLDER`.
const BUILT_FOLDER: &str = "dist";
/// Where the user loads the unpacked folder.
const EXTENSIONS_PAGE: &str = "chrome://extensions";
/// The app that opens `EXTENSIONS_PAGE`: the default browser may not be Chrome.
#[cfg(target_os = "macos")]
const CHROME: &str = "Google Chrome";
#[cfg(not(target_os = "macos"))]
const CHROME: &str = "chrome";

/// The browser the extension runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ChromeBrowser {
    Chrome,
    Edge,
    Brave,
    /// Another Chromium browser, such as Arc or Vivaldi.
    Chromium,
    /// An extension older than this app names no browser.
    Unnamed,
}

/// The extension's version, from its manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionVersion {
    Named {
        version: String,
    },
    /// An extension too old to send its version.
    Unnamed,
}

impl ExtensionVersion {
    fn of(version: Option<String>) -> Self {
        version.map_or(Self::Unnamed, |version| Self::Named { version })
    }
}

/// Whether the extension reaches the app. Times are UTC, RFC 3339; the webview shows the cached server zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExtensionStatus {
    /// The host never stored a hello on this Mac: the extension is not installed, or Chrome
    /// cannot start the host.
    NeverSeen,
    /// A hello or an open port within the last 35 minutes.
    Connected {
        version: ExtensionVersion,
        browser: ChromeBrowser,
        last_seen_at: String,
    },
    /// Nothing from the extension for 35 minutes.
    Stale { last_seen_at: String },
    /// The last hello spoke another native protocol, so the host refused it. Updating the
    /// extension or the app fixes it.
    VersionMismatch {
        extension_version: ExtensionVersion,
        app_version: String,
    },
}

const fn browser_of(browser: ExtensionBrowser) -> ChromeBrowser {
    match browser {
        ExtensionBrowser::Chrome => ChromeBrowser::Chrome,
        ExtensionBrowser::Edge => ChromeBrowser::Edge,
        ExtensionBrowser::Brave => ChromeBrowser::Brave,
        ExtensionBrowser::Chromium => ChromeBrowser::Chromium,
    }
}

/// The status of the last hello at `now`. A refused protocol wins over age: the extension's
/// retries keep the time fresh while Chrome runs, and the refusal is the fact to fix.
fn status_of(presence: Option<ExtensionPresence>, now: Timestamp) -> ExtensionStatus {
    let Some(presence) = presence else {
        return ExtensionStatus::NeverSeen;
    };
    if presence.protocol != PROTOCOL_VERSION {
        return ExtensionStatus::VersionMismatch {
            extension_version: ExtensionVersion::of(presence.extension_version),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
        };
    }
    let last_seen_at = presence.last_seen_at.to_string();
    if now.duration_since(presence.last_seen_at) > STALE_AFTER {
        return ExtensionStatus::Stale { last_seen_at };
    }
    ExtensionStatus::Connected {
        version: ExtensionVersion::of(presence.extension_version),
        browser: presence.browser.map_or(ChromeBrowser::Unnamed, browser_of),
        last_seen_at,
    }
}

/// The local read of the extension's status, for `setup_facts` too.
pub fn read_status(app: &AppHandle) -> Result<ExtensionStatus, CommandError> {
    let shared = app.try_state::<SharedOutbox>().ok_or_else(|| {
        CommandError::new("The outbox did not open, so the extension's status is unknown.")
    })?;
    let presence = lifefs_native_host::extension_presence(&shared.outbox).map_err(|error| {
        crate::log::warn(
            "extension.status_read_failed",
            &format!("the extension's last hello could not be read: {error}"),
        );
        CommandError::new("The extension's status could not be read.")
    })?;
    Ok(status_of(presence, Timestamp::now()))
}

/// Whether the Chrome extension reaches the app, and its version and browser.
///
/// # Errors
///
/// A `CommandError` when the outbox did not open or its row does not read.
#[tauri::command]
#[specta::specta]
pub fn extension_status(app: AppHandle) -> Result<ExtensionStatus, CommandError> {
    read_status(&app)
}

/// Where the user gets the extension. Only an unpacked load exists until the extension is in
/// the Chrome Web Store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "route", rename_all = "snake_case")]
pub enum ExtensionInstallRoute {
    /// The built extension, for "Load unpacked" in `chrome://extensions`.
    /// `reveal_extension_folder` shows it in Finder.
    Unpacked { folder: String },
    /// The source is here but not built: `bun run build` in `source_folder` writes it.
    NotBuilt { source_folder: String },
    /// A dev build with no source checkout on this Mac.
    NoSource,
    /// An installed app whose bundle holds no extension.
    NotBundled,
}

fn install_route(app: &AppHandle) -> ExtensionInstallRoute {
    if cfg!(debug_assertions) {
        return checkout_route();
    }
    let folder = meet_extension::data_folder(app);
    // "Show in Finder" copies a bundled extension back into a folder that lost it.
    if folder.join("manifest.json").is_file() || meet_extension::is_bundled(app) {
        return ExtensionInstallRoute::Unpacked {
            folder: shown(&folder),
        };
    }
    ExtensionInstallRoute::NotBundled
}

fn checkout_route() -> ExtensionInstallRoute {
    let source = Path::new(SOURCE_FOLDER);
    let built = source.join(BUILT_FOLDER);
    if built.join("manifest.json").is_file() {
        return ExtensionInstallRoute::Unpacked {
            folder: shown(&built),
        };
    }
    if source.join("manifest.json").is_file() {
        return ExtensionInstallRoute::NotBuilt {
            source_folder: shown(source),
        };
    }
    ExtensionInstallRoute::NoSource
}

/// The path with `..` resolved, so Finder and the page show a plain folder.
fn shown(folder: &Path) -> String {
    folder
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(folder))
        .display()
        .to_string()
}

#[tauri::command]
#[specta::specta]
pub fn extension_install_route(app: AppHandle) -> ExtensionInstallRoute {
    install_route(&app)
}

/// Shows the built extension folder in Finder. The installed app copies the bundled extension
/// again first, which repairs a folder with missing files.
///
/// # Errors
///
/// A `CommandError` when the folder is not built, the copy failed or Finder did not open.
#[tauri::command]
#[specta::specta]
pub async fn reveal_extension_folder(app: AppHandle) -> Result<(), CommandError> {
    if !cfg!(debug_assertions) {
        // The copy reads and writes the whole folder and may wait behind the launch copy, so it
        // runs off the async runtime's threads.
        let copy_app = app.clone();
        let copy_outcome = tauri::async_runtime::spawn_blocking(move || {
            meet_extension::copy_bundled(&copy_app, Recopy::Always)
        })
        .await;
        let failure_kind = match copy_outcome {
            Ok(Ok(_)) => None,
            Ok(Err(failure)) => Some(failure.kind()),
            Err(_) => Some("extension.copy_panicked"),
        };
        if let Some(kind) = failure_kind {
            tracing::warn!(
                error.kind = "extension.repair_failed",
                error.type = kind,
                "the bundled extension did not copy into the data folder"
            );
            return Err(CommandError::new(
                "lifefs could not copy the extension into its data folder. Reinstall lifefs.",
            ));
        }
    }
    let folder = match install_route(&app) {
        ExtensionInstallRoute::Unpacked { folder } => folder,
        ExtensionInstallRoute::NotBuilt { .. }
        | ExtensionInstallRoute::NoSource
        | ExtensionInstallRoute::NotBundled => {
            return Err(CommandError::new(
                "This Mac has no built extension, so there is no folder to show.",
            ));
        }
    };
    app.opener().reveal_item_in_dir(&folder).map_err(|_| {
        log::warn(
            "extension.reveal_failed",
            "Finder did not open the extension folder",
        );
        CommandError::new("Finder did not open the extension folder.")
    })
}

/// Opens Chrome's extensions page, where the user loads the unpacked folder.
///
/// # Errors
///
/// A `CommandError` when Chrome did not open the page.
#[tauri::command]
#[specta::specta]
pub fn open_chrome_extensions(app: AppHandle) -> Result<(), CommandError> {
    app.opener()
        .open_url(EXTENSIONS_PAGE, Some(CHROME))
        .map_err(|_| {
            log::warn(
                "extension.chrome_open_failed",
                "Chrome did not open the extensions page",
            );
            CommandError::new("Chrome did not open. Open chrome://extensions yourself.")
        })
}
