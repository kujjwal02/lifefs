//! The commands the webviews call, typed for TypeScript by tauri-specta. Server data does not pass
//! through here: the webviews read the server with `@lifefs/api-client`.

// Tauri hands commands their `State` and `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

use std::path::PathBuf;
use std::sync::Arc;

use lifefs_outbox::Outbox;
use lifefs_settings::{Appearance, NotesSettings};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_dialog::DialogExt as _;
use tauri_plugin_opener::OpenerExt as _;

use crate::outbox_drain::on_outbox;
use crate::state::{DesktopState, apply_appearance};
use crate::windows::{self, SettingsPane};

/// A failed command, with a message for the user.
#[derive(Debug, Serialize, specta::Type)]
pub struct CommandError {
    pub message: String,
}

impl CommandError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// How the webview reaches the server.
#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServerConnection {
    Ready {
        base_url: String,
        token: String,
    },
    /// No device token in the Keychain yet.
    NoToken {
        base_url: String,
    },
}

#[tauri::command]
#[specta::specta]
pub fn server_connection(state: State<'_, DesktopState>) -> ServerConnection {
    connection_of(&state.server())
}

fn connection_of(server: &crate::server::ServerClient) -> ServerConnection {
    let base_url = server.base_url().as_str().trim_end_matches('/').to_owned();
    match server.token() {
        Some(token) => ServerConnection::Ready {
            base_url,
            token: token.reveal().to_owned(),
        },
        None => ServerConnection::NoToken { base_url },
    }
}

/// Reads the Keychain again after the user added the token.
#[tauri::command]
#[specta::specta]
pub fn reconnect_server(state: State<'_, DesktopState>) -> Result<ServerConnection, CommandError> {
    state
        .reconnect()
        .map(|server| connection_of(&server))
        .map_err(|error| CommandError::new(error.to_string()))
}

/// The per-Mac settings and the login item's state.
#[derive(Debug, Serialize, Deserialize, specta::Type)]
pub struct DesktopPreferences {
    pub appearance: Appearance,
    pub notify_note_ready: bool,
    pub open_at_login: bool,
}

#[tauri::command]
#[specta::specta]
pub fn desktop_preferences(app: AppHandle, state: State<'_, DesktopState>) -> DesktopPreferences {
    let settings = state.settings();
    DesktopPreferences {
        appearance: settings.appearance,
        notify_note_ready: settings.notify_note_ready,
        // An unreadable login item reads as off; turning it on rewrites it.
        open_at_login: app.autolaunch().is_enabled().unwrap_or(false),
    }
}

#[tauri::command]
#[specta::specta]
pub fn set_appearance(
    app: AppHandle,
    state: State<'_, DesktopState>,
    appearance: Appearance,
) -> Result<(), CommandError> {
    state
        .change_settings(|settings| settings.appearance = appearance)
        .map_err(|error| CommandError::new(error.to_string()))?;
    apply_appearance(&app, appearance);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn set_notify_note_ready(
    state: State<'_, DesktopState>,
    is_on: bool,
) -> Result<(), CommandError> {
    state
        .change_settings(|settings| settings.notify_note_ready = is_on)
        .map(|_| ())
        .map_err(|error| CommandError::new(error.to_string()))
}

/// Turns the login item (a `LaunchAgent`) on or off and returns the state macOS now reports.
#[tauri::command]
#[specta::specta]
pub fn set_open_at_login(app: AppHandle, is_on: bool) -> Result<bool, CommandError> {
    let launcher = app.autolaunch();
    let changed = if is_on {
        launcher.enable()
    } else {
        launcher.disable()
    };
    changed.map_err(|error| CommandError::new(format!("macOS refused the login item: {error}")))?;
    launcher
        .is_enabled()
        .map_err(|error| CommandError::new(format!("could not read the login item: {error}")))
}

#[tauri::command]
#[specta::specta]
pub fn open_settings(app: AppHandle, pane: SettingsPane) {
    windows::open_settings(&app, pane);
}

#[tauri::command]
#[specta::specta]
pub fn open_inspector(app: AppHandle) {
    windows::open_inspector(&app, None);
}

#[tauri::command]
#[specta::specta]
pub fn hide_tray(app: AppHandle) {
    windows::hide_tray(&app);
}

#[tauri::command]
#[specta::specta]
pub fn quit(app: AppHandle) {
    app.exit(0);
}

/// Opens a note in the default markdown app. Only an existing `.md` file at an absolute path.
#[tauri::command]
#[specta::specta]
pub fn open_note(app: AppHandle, path: String) -> Result<(), CommandError> {
    let note = PathBuf::from(&path);
    let is_note = note.is_absolute() && note.extension().is_some_and(|extension| extension == "md");
    if !is_note || !note.is_file() {
        return Err(CommandError::new(
            "The note file is missing. Reprocess the meeting to write it again.",
        ));
    }
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|error| CommandError::new(format!("macOS could not open the note: {error}")))
}

/// Opens the notes folder in Finder, creating it when the first note has not been written yet.
/// `None`, while the server has not answered, opens the default folder.
#[tauri::command]
#[specta::specta]
pub fn open_notes_folder(app: AppHandle, path: Option<String>) -> Result<(), CommandError> {
    let folder = if let Some(path) = path {
        PathBuf::from(path)
    } else {
        let home = directories::BaseDirs::new()
            .ok_or_else(|| CommandError::new("macOS reports no home folder."))?;
        NotesSettings::default().folder_or_default(home.home_dir())
    };
    if !folder.is_absolute() {
        return Err(CommandError::new(
            "The notes folder must be an absolute path.",
        ));
    }
    // Finder opens a folder with an extension (`.app`, `.bundle`) as a package: it would launch.
    if folder.extension().is_some() {
        return Err(CommandError::new(
            "The notes folder name cannot end in an extension such as .app.",
        ));
    }
    std::fs::create_dir_all(&folder).map_err(|error| {
        CommandError::new(format!("Could not create the notes folder: {error}"))
    })?;
    app.opener()
        .open_path(folder.display().to_string(), None::<&str>)
        .map_err(|error| CommandError::new(format!("Finder could not open the folder: {error}")))
}

/// Asks for a new notes folder. `None` when the user cancels.
#[tauri::command]
#[specta::specta]
pub async fn choose_notes_folder(app: AppHandle, current: Option<String>) -> Option<String> {
    let mut dialog = app.dialog().file().set_title("Choose the notes folder");
    if let Some(current) = current {
        dialog = dialog.set_directory(current);
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder())
        .await
        .ok()
        .flatten()?;
    picked
        .into_path()
        .ok()
        .map(|path| path.display().to_string())
}

/// The outbox the drainer empties, shared with the tray's Stop. Absent when it did not open.
pub struct SharedOutbox(pub Arc<Outbox>);

/// Asks the Meet tab capturing `session_id` to stop: the native host reads the request from the
/// outbox and tells the extension. The server has already ended the call.
#[tauri::command]
#[specta::specta]
pub async fn request_tab_stop(app: AppHandle, session_id: String) -> Result<(), CommandError> {
    let Some(outbox) = app.try_state::<SharedOutbox>() else {
        return Err(CommandError::new(
            "The call ended, but the Meet tab keeps capturing: the outbox did not open.",
        ));
    };
    on_outbox(&outbox.0, move |outbox| outbox.request_stop(&session_id))
        .await
        .ok_or_else(|| {
            CommandError::new("The call ended, but the Meet tab could not be told to stop.")
        })
}
