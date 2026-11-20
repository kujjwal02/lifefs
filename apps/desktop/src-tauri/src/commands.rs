//! The commands the webviews call, typed for TypeScript by tauri-specta. Server data does not pass
//! through here: the webviews read the server with `@lifefs/api-client`.

// Tauri hands commands their `State` and `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

pub mod outbox;

use lifefs_settings::Appearance;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_dialog::DialogExt as _;

use crate::device_token::{DeviceToken, TokenFile};
use crate::state::{DesktopState, apply_appearance};
use crate::windows::{self, MainTarget, SettingsPane};
use outbox::SharedOutbox;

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

/// How the webview reaches the server. The token is a `DeviceToken`, so `Debug` prints it as
/// `<set>` and only serializing it for the webview writes the text.
#[derive(Debug, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServerConnection {
    Ready {
        base_url: String,
        #[specta(type = String)]
        token: DeviceToken,
    },
    /// No device token file yet.
    NoToken { base_url: String },
    /// Group or others can read the token file, or another user owns it, so the app refuses it.
    TokenFileExposed { base_url: String, path: String },
}

#[tauri::command]
#[specta::specta]
pub fn server_connection(state: State<'_, DesktopState>) -> ServerConnection {
    connection_of(&state.server())
}

fn connection_of(server: &crate::server::ServerClient) -> ServerConnection {
    let base_url = server.base_url().as_str().trim_end_matches('/').to_owned();
    match server.token_file() {
        TokenFile::Present(token) => ServerConnection::Ready {
            base_url,
            token: token.clone(),
        },
        TokenFile::Missing => ServerConnection::NoToken { base_url },
        TokenFile::Exposed { path } => ServerConnection::TokenFileExposed {
            base_url,
            path: path.display().to_string(),
        },
    }
}

/// Reads the token file again after the user added the token, and wakes a paused drainer.
#[tauri::command]
#[specta::specta]
pub fn reconnect_server(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ServerConnection, CommandError> {
    let server = state
        .reconnect()
        .map_err(|error| CommandError::new(error.to_string()))?;
    if let Some(shared) = app.try_state::<SharedOutbox>() {
        shared.drain.wake();
    }
    Ok(connection_of(&server))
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
pub fn open_main(app: AppHandle, target: MainTarget) {
    windows::open_main(&app, target);
}

/// The view the main window was asked to show while it had no listener. The page calls this when
/// it mounts and on each `ShowMainView`.
#[tauri::command]
#[specta::specta]
pub fn take_pending_main_view(pending: State<'_, windows::PendingMainView>) -> Option<MainTarget> {
    pending.take()
}

#[tauri::command]
#[specta::specta]
pub fn open_inspector(app: AppHandle) {
    windows::open_inspector(&app, None);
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
