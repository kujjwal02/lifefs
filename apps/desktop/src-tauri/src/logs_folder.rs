//! The desktop's daily log files in Finder: Settings, Advanced opens their folder, and the menu's
//! Show log file selects the newest file (meeting-capture `crates/app/src/tray.rs:938-948` at
//! 9ea7e3a).

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `AppHandle` by value"
)]

use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
use crate::log;
use crate::state::DesktopState;

/// Opens the logs folder in Finder. Telemetry creates it at launch, before any window opens.
///
/// # Errors
///
/// A `CommandError` when Finder does not open the folder.
#[tauri::command]
#[specta::specta]
pub fn reveal_logs_folder(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    app.opener()
        .open_path(state.dirs().logs().display().to_string(), None::<&str>)
        .map_err(|_| {
            log::warn("logs.reveal_failed", "Finder did not open the logs folder");
            CommandError::new("Finder did not open the logs folder.")
        })
}

/// Selects the newest daily log file in Finder: today's, once the app has logged today. The
/// folder opens when it holds no file or cannot be listed.
pub fn reveal_newest_log(app: &AppHandle) {
    let folder = app.state::<DesktopState>().dirs().logs();
    let newest =
        telemetry::newest_log_file(&folder, telemetry::Service::Desktop).unwrap_or_else(|_| {
            log::warn(
                "logs.list_failed",
                "the logs folder could not be listed, so it opens instead",
            );
            None
        });
    let shown = match newest {
        Some(file) => app.opener().reveal_item_in_dir(file),
        None => app
            .opener()
            .open_path(folder.display().to_string(), None::<&str>),
    };
    if shown.is_err() {
        log::warn("logs.reveal_failed", "Finder did not show the log file");
    }
}
