//! The commands the webviews call, typed for TypeScript by tauri-specta. Server data does not pass
//! through here: the webviews read the server with `@lifefs/api-client`.

// Tauri hands commands their `State` and `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

use lifefs_device_token::{DeviceToken, DeviceTokenProblem};
use lifefs_settings::{Appearance, CallLanguage, MediaRetention, MeetingCaptureFolder};
use serde::Serialize;
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_dialog::DialogExt as _;

use crate::media_purge::{NotOldAppFolder, OLD_APP_JOB_STORE, old_app_folder};
use crate::server::TokenFile;
use crate::state::{DesktopState, apply_appearance};
use crate::windows::{self, MainTarget, SettingsPane};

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

/// A server token on its way to the webview's server client: the one place that writes the
/// token's text. `Debug` prints `<set>`, as `DeviceToken` does.
#[derive(Debug)]
pub struct WebviewToken(DeviceToken);

impl Serialize for WebviewToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.reveal())
    }
}

/// How the webview reaches the server. `Debug` prints the token as `<set>`.
#[derive(Debug, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServerConnection {
    Ready {
        base_url: String,
        #[specta(type = String)]
        token: WebviewToken,
    },
    /// No token yet, or a file that is empty, unreadable or malformed. `path` is the file to
    /// write, with `~` for the home folder.
    NoToken { base_url: String, path: String },
    /// Group or others can read the token file, or another user owns it, so the app refuses it.
    /// `path` is the file, with `~` for the home folder.
    TokenFileExposed { base_url: String, path: String },
}

/// The server and the token for the calling window: the main window token for the main window
/// (decision 68), the device token for Settings and the inspector. A token the app could not use
/// is read again first, so a file written after launch works on the window's next try.
#[tauri::command]
#[specta::specta]
pub fn server_connection(
    app: AppHandle,
    webview: tauri::Webview,
    state: State<'_, DesktopState>,
) -> ServerConnection {
    let file = if webview.label() == windows::MAIN {
        TokenFile::MainWindow
    } else {
        TokenFile::Device
    };
    let server = state.server();
    let is_reread = server.token(file).is_err() && state.may_reread_tokens();
    let server = if is_reread {
        let reread = crate::server_watch::reconnect_now(&app);
        // The menu and the drainer read the same client, so the menu shows the fix too.
        tauri::async_runtime::spawn(async move { crate::server_watch::refresh(&app).await });
        reread.unwrap_or(server)
    } else {
        server
    };
    connection_of(&server, file)
}

fn connection_of(server: &crate::server::ServerClient, file: TokenFile) -> ServerConnection {
    let base_url = server.base_url().as_str().trim_end_matches('/').to_owned();
    match server.token(file) {
        Ok(token) => ServerConnection::Ready {
            base_url,
            token: WebviewToken(token.clone()),
        },
        Err(DeviceTokenProblem::Exposed) => ServerConnection::TokenFileExposed {
            base_url,
            path: file.shown_path(),
        },
        Err(
            DeviceTokenProblem::Missing
            | DeviceTokenProblem::Unreadable
            | DeviceTokenProblem::Malformed,
        ) => ServerConnection::NoToken {
            base_url,
            path: file.shown_path(),
        },
    }
}

/// The per-Mac settings and the login item's state.
#[derive(Debug, Serialize, specta::Type)]
pub struct DesktopPreferences {
    pub appearance: Appearance,
    pub notify_note_ready: bool,
    pub remind_calendar_events: bool,
    pub call_language: CallLanguage,
    /// Days after a call before its media leaves this Mac, once Drive holds a copy (decision 84).
    pub media_retention_days: u16,
    /// The old meeting-capture app's data folder (decision 96). `None` until the owner picks it.
    pub meeting_capture_folder: Option<String>,
    pub open_at_login: bool,
}

#[tauri::command]
#[specta::specta]
pub fn desktop_preferences(app: AppHandle, state: State<'_, DesktopState>) -> DesktopPreferences {
    let settings = state.settings();
    DesktopPreferences {
        appearance: settings.appearance,
        notify_note_ready: settings.notify_note_ready,
        remind_calendar_events: settings.remind_calendar_events,
        call_language: settings.call_language,
        media_retention_days: settings.media_retention_days.days(),
        meeting_capture_folder: settings
            .meeting_capture_folder
            .as_ref()
            .map(|folder| folder.as_path().display().to_string()),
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

/// Turns calendar reminders on or off. The reminder loop reads the setting at each poll.
#[tauri::command]
#[specta::specta]
pub fn set_remind_calendar_events(
    state: State<'_, DesktopState>,
    is_on: bool,
) -> Result<(), CommandError> {
    state
        .change_settings(|settings| settings.remind_calendar_events = is_on)
        .map(|_| ())
        .map_err(|error| CommandError::new(error.to_string()))
}

/// Sets how many days a call's media stays on this Mac. The purge sends it with its next check.
///
/// # Errors
///
/// A number outside 1 to 3650, named with the field and the range, or a failed file write.
#[tauri::command]
#[specta::specta]
pub fn set_media_retention_days(
    state: State<'_, DesktopState>,
    days: u32,
) -> Result<(), CommandError> {
    let retention =
        MediaRetention::from_days(days).map_err(|error| CommandError::new(error.to_string()))?;
    state
        .change_settings(|settings| settings.media_retention_days = retention)
        .map(|_| ())
        .map_err(|error| CommandError::new(error.to_string()))
}

/// Sets the language of this Mac's calls. A call whose job has started keeps the language it
/// pinned; the next call reads this one.
#[tauri::command]
#[specta::specta]
pub fn set_call_language(
    state: State<'_, DesktopState>,
    language: CallLanguage,
) -> Result<(), CommandError> {
    state
        .change_settings(|settings| settings.call_language = language)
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

/// The view the main window was asked to show while it had no listener. The page calls this when
/// it mounts and on each `ShowMainView`.
#[tauri::command]
#[specta::specta]
pub fn take_pending_main_view(pending: State<'_, windows::PendingMainView>) -> Option<MainTarget> {
    pending.take()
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

/// Asks for the old meeting-capture app's data folder and stores it (decision 96). `None` when the
/// user cancels.
///
/// # Errors
///
/// A path that is not absolute, a folder the purge would refuse (no old app job store, or not
/// readable), each named with the field, or a failed settings write.
#[tauri::command]
#[specta::specta]
pub async fn choose_meeting_capture_folder(app: AppHandle) -> Result<Option<String>, CommandError> {
    // Read through the handle: a borrowed `State` in an async command trips clippy on Tauri's
    // generated wrapper.
    let state = app.state::<DesktopState>();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Choose the meeting-capture data folder");
    if let Some(current) = state.settings().meeting_capture_folder {
        dialog = dialog.set_directory(current.as_path());
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder())
        .await
        .map_err(|error| CommandError::new(format!("The folder dialog failed: {error}")))?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|error| {
        CommandError::new(format!("The picked folder is not a local path: {error}"))
    })?;
    let folder = MeetingCaptureFolder::new(path).map_err(|reason| {
        CommandError::new(format!(
            "The folder was not saved: meeting_capture_folder {reason}."
        ))
    })?;
    // The purge's own rule, so a folder saved here is one the purge erases from.
    let checked = folder.as_path().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || old_app_folder(&checked))
        .await
        .map_err(|_| {
            CommandError::new(
                "The folder was not saved: meeting_capture_folder could not be checked. Try again.",
            )
        })?
        .map_err(|refusal| CommandError::new(refusal_message(refusal)))?;
    let shown = folder.as_path().display().to_string();
    state
        .change_settings(|settings| settings.meeting_capture_folder = Some(folder))
        .map_err(|error| CommandError::new(error.to_string()))?;
    Ok(Some(shown))
}

/// Why the picked folder was not saved, in words the Settings row shows.
fn refusal_message(refusal: NotOldAppFolder) -> String {
    match refusal {
        NotOldAppFolder::Unreadable => {
            "The folder was not saved: meeting_capture_folder cannot be read. Pick a folder \
             this Mac can open."
                .to_owned()
        }
        NotOldAppFolder::NoJobStore => format!(
            "The folder was not saved: meeting_capture_folder has no {OLD_APP_JOB_STORE} it can \
             read, so it is not meeting-capture's data folder. Pick the folder that holds it."
        ),
    }
}

/// Unsets the old meeting-capture app's data folder. A deleted imported meeting's old call log
/// then waits, and the purge warns, until a folder is chosen again.
///
/// # Errors
///
/// A failed settings write.
#[tauri::command]
#[specta::specta]
pub fn clear_meeting_capture_folder(state: State<'_, DesktopState>) -> Result<(), CommandError> {
    state
        .change_settings(|settings| settings.meeting_capture_folder = None)
        .map(|_| ())
        .map_err(|error| CommandError::new(error.to_string()))
}
