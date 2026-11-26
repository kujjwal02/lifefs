//! The folder of the desktop's daily log files, shown in Finder from Settings, Advanced.

// Tauri hands commands their `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::CommandError;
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
        .map_err(|_| CommandError::new("Finder did not open the logs folder."))
}
