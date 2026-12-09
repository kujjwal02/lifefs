//! The macOS permissions the Settings Recording and General panes show under the features that
//! need them, read with no prompt, and the Grant button. A request is the only call here that can show a macOS prompt.

use std::collections::BTreeSet;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_core::SourceKind;
use lifefs_permissions::{Permission, PermissionState, Permissions};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::call_permissions::{self, CallAudioHere, CallPermission};
use crate::commands::CommandError;
use crate::sibling_binary::{self, SiblingBinary};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    Microphone,
    SystemAudio,
    ScreenRecording,
    Accessibility,
    InputMonitoring,
    Calendar,
    Notifications,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAnswer {
    Granted,
    Denied,
    NotDetermined,
    Unknown,
}

/// Whether the next call on this Mac asks for a permission, so Settings marks a refusal as
/// needing the user by the same rule as the menu's refusal rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum NextCall {
    Asks,
    /// The permission is no call permission, or the source that needs it is paused here.
    Skips,
}

#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
pub struct PermissionRow {
    pub permission: PermissionKind,
    pub answer: PermissionAnswer,
    pub next_call: NextCall,
}

const fn kind_of(permission: Permission) -> PermissionKind {
    match permission {
        Permission::Microphone => PermissionKind::Microphone,
        Permission::SystemAudio => PermissionKind::SystemAudio,
        Permission::ScreenRecording => PermissionKind::ScreenRecording,
        Permission::Accessibility => PermissionKind::Accessibility,
        Permission::InputMonitoring => PermissionKind::InputMonitoring,
        Permission::Calendar => PermissionKind::Calendar,
        Permission::Notifications => PermissionKind::Notifications,
    }
}

const fn permission_of(kind: PermissionKind) -> Permission {
    match kind {
        PermissionKind::Microphone => Permission::Microphone,
        PermissionKind::SystemAudio => Permission::SystemAudio,
        PermissionKind::ScreenRecording => Permission::ScreenRecording,
        PermissionKind::Accessibility => Permission::Accessibility,
        PermissionKind::InputMonitoring => Permission::InputMonitoring,
        PermissionKind::Calendar => Permission::Calendar,
        PermissionKind::Notifications => Permission::Notifications,
    }
}

const fn call_permission_of(kind: PermissionKind) -> Option<CallPermission> {
    match kind {
        PermissionKind::Microphone => Some(CallPermission::Microphone),
        PermissionKind::SystemAudio => Some(CallPermission::SystemAudio),
        PermissionKind::ScreenRecording => Some(CallPermission::ScreenRecording),
        PermissionKind::Accessibility => Some(CallPermission::Accessibility),
        PermissionKind::InputMonitoring
        | PermissionKind::Calendar
        | PermissionKind::Notifications => None,
    }
}

fn next_call_of(
    kind: PermissionKind,
    paused_here: &BTreeSet<SourceKind>,
    call_audio: CallAudioHere,
) -> NextCall {
    match call_permission_of(kind) {
        Some(permission) if permission.is_used(paused_here, call_audio) => NextCall::Asks,
        Some(_) | None => NextCall::Skips,
    }
}

const fn answer_of(state: PermissionState) -> PermissionAnswer {
    match state {
        PermissionState::Granted => PermissionAnswer::Granted,
        PermissionState::Denied => PermissionAnswer::Denied,
        PermissionState::NotDetermined => PermissionAnswer::NotDetermined,
        PermissionState::Unknown => PermissionAnswer::Unknown,
    }
}

/// Builds the one `Permissions` the app holds. With no capture helper or no marker folder the
/// pane's commands say so; the rest of the app runs.
pub fn start(app: &AppHandle) {
    let marker = app.state::<DesktopState>().dirs().permission_marker();
    // The permissions crate refuses a marker whose folder others can read.
    let Some(folder) = marker.parent() else {
        return;
    };
    let made = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .and_then(|()| std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)));
    if made.is_err() {
        crate::log::error(
            "permissions.marker_folder_failed",
            "could not make the permission marker folder",
        );
        return;
    }
    let Ok(helper) = sibling_binary::locate(SiblingBinary::CaptureHelper) else {
        crate::log::error(
            "permissions.helper_missing",
            "the lifefs-capture binary was not found, so Settings shows no permissions",
        );
        return;
    };
    match Permissions::with_capture_helper(marker, helper) {
        Ok(permissions) => {
            app.manage(Arc::new(permissions));
        }
        Err(error) => {
            tracing::error!(exception.message = %error, "the permission reader did not start");
        }
    }
}

fn held(app: &AppHandle) -> Result<Arc<Permissions>, CommandError> {
    app.try_state::<Arc<Permissions>>()
        .map(|permissions| Arc::clone(&permissions))
        .ok_or_else(|| {
            CommandError::new(
                "Permissions cannot be read: the lifefs-capture helper was not found.",
            )
        })
}

/// What the capture helper last met for system audio. macOS reads that permission as Unknown,
/// so a refusal the helper met is the one sign of a Denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HelperAudio {
    #[default]
    NoneReported,
    Refused,
}

#[derive(Debug, Default)]
pub struct HelperAudioAnswer(Mutex<HelperAudio>);

/// Called when a capture finds system audio refused, so Settings shows it as needing the user.
pub fn note_system_audio_refused(app: &AppHandle) {
    if let Some(held) = app.try_state::<HelperAudioAnswer>() {
        *held.0.lock().unwrap_or_else(PoisonError::into_inner) = HelperAudio::Refused;
    }
}

fn helper_audio(app: &AppHandle) -> HelperAudio {
    app.try_state::<HelperAudioAnswer>()
        .map_or(HelperAudio::NoneReported, |held| {
            *held.0.lock().unwrap_or_else(PoisonError::into_inner)
        })
}

async fn rows(
    app: &AppHandle,
    permissions: &Permissions,
) -> Result<Vec<PermissionRow>, CommandError> {
    let statuses = permissions
        .statuses()
        .await
        .map_err(|error| CommandError::new(format!("Permissions could not be read: {error}")))?;
    let helper = helper_audio(app);
    let paused_here = call_permissions::paused_here(app);
    let call_audio = CallAudioHere::of_run(app);
    Ok(statuses
        .into_iter()
        .map(|status| {
            // macOS's answer wins whenever it gives one; the helper's refusal fills an Unknown.
            let state = match (status.permission, status.state, helper) {
                (Permission::SystemAudio, PermissionState::Unknown, HelperAudio::Refused) => {
                    PermissionState::Denied
                }
                (_, state, _) => state,
            };
            let permission = kind_of(status.permission);
            PermissionRow {
                permission,
                answer: answer_of(state),
                next_call: next_call_of(permission, &paused_here, call_audio),
            }
        })
        .collect())
}

/// The seven permissions. Never prompts.
///
/// # Errors
///
/// A `CommandError` when the reader did not start or macOS did not answer.
#[tauri::command]
#[specta::specta]
pub async fn permission_rows(app: AppHandle) -> Result<Vec<PermissionRow>, CommandError> {
    let permissions = held(&app)?;
    rows(&app, &permissions).await
}

/// The rows as the pane shows them, for a background reader. Setup and the launch check treat a
/// failure as "not ready", never as an answer, so the error stays an error.
///
/// # Errors
///
/// A `CommandError` when the reader did not start or macOS did not answer.
pub async fn read_rows(app: &AppHandle) -> Result<Vec<PermissionRow>, CommandError> {
    let permissions = held(app)?;
    rows(app, &permissions).await
}

#[must_use]
pub fn answer_in(rows: &[PermissionRow], permission: PermissionKind) -> PermissionAnswer {
    rows.iter()
        .find(|row| row.permission == permission)
        .map_or(PermissionAnswer::Unknown, |row| row.answer)
}

/// The Request button: asks macOS, which may prompt, or opens System Settings on a second ask.
/// Returns the rows after it.
///
/// # Errors
///
/// A `CommandError` that says why the request did not run.
#[tauri::command]
#[specta::specta]
pub async fn request_permission(
    app: AppHandle,
    permission: PermissionKind,
) -> Result<Vec<PermissionRow>, CommandError> {
    let permissions = held(&app)?;
    // The answer is read again below; only a failure to ask is an error.
    permissions
        .request(permission_of(permission))
        .await
        .map_err(|error| CommandError::new(format!("The request did not run: {error}")))?;
    rows(&app, &permissions).await
}

/// One permission's answer for a background reader, with no prompt. `Unknown` when the
/// permission store did not start or the read failed; a failed read is logged.
pub async fn answer(app: &AppHandle, permission: Permission) -> PermissionState {
    let Some(permissions) = app
        .try_state::<Arc<Permissions>>()
        .map(|held| Arc::clone(&held))
    else {
        crate::log::debug(
            "permission.store_missing",
            "the permission store did not start",
        );
        return PermissionState::Unknown;
    };
    match permissions.status(permission).await {
        Ok(state) => state,
        Err(error) => {
            crate::log::warn(
                "permission.read_failed",
                &format!("a permission could not be read: {error}"),
            );
            PermissionState::Unknown
        }
    }
}
