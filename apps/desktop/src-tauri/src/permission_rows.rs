//! The Settings Permissions pane: the seven macOS permissions, read with no prompt, and the
//! Request button. A request is the only call here that can show a macOS prompt.

use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::sync::Arc;

use lifefs_permissions::{Permission, PermissionState, Permissions};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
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

#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
pub struct PermissionRow {
    pub permission: PermissionKind,
    pub answer: PermissionAnswer,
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
            "the lifefs-capture binary was not found, so the Permissions pane is off",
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

async fn rows(permissions: &Permissions) -> Result<Vec<PermissionRow>, CommandError> {
    let statuses = permissions
        .statuses()
        .await
        .map_err(|error| CommandError::new(format!("Permissions could not be read: {error}")))?;
    Ok(statuses
        .into_iter()
        .map(|status| PermissionRow {
            permission: kind_of(status.permission),
            answer: answer_of(status.state),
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
    rows(&permissions).await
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
    rows(&permissions).await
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
