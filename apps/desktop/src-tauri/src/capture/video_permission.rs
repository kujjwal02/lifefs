//! Screen Recording for the huddle video. The first huddle that records is the permission's
//! first use: it reads the permission and, when the user never answered, asks macOS once. A
//! denial read before any ask posts one notification and no video starts. After an ask the
//! answer is unknown, since macOS returns while its prompt is still open; the video helper then
//! reports a refusal itself. macOS applies a new Screen Recording grant only to a
//! relaunched app, so an answer is kept for the app's life.

use std::sync::{Arc, Mutex, PoisonError};

use lifefs_capture_supervisor::PermissionService;
use lifefs_permissions::{Permission, PermissionState, Permissions};
use tauri::{AppHandle, Manager as _};

use super::notices::{self, CaptureNotice};

/// What the app knows of Screen Recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VideoPermission {
    /// No huddle has recorded yet.
    Unread,
    /// A read, or the macOS prompt, is open. No video starts until it answers.
    Reading,
    Granted,
    /// No video can record.
    Denied,
    /// The permission could not be read. The video helper reports its own denial.
    Unknown,
}

impl VideoPermission {
    const fn name(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Reading => "reading",
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::Unknown => "unknown",
        }
    }
}

/// Whether the huddle video may start now. The first call starts the read off this thread and
/// answers `false` until it is in. A denial reaches the user once, named in the log by the log
/// id of the huddle that asked.
pub(super) fn allows_video(
    app: &AppHandle,
    permission: &Arc<Mutex<VideoPermission>>,
    log_id: impl FnOnce() -> String,
) -> bool {
    let mut state = permission.lock().unwrap_or_else(PoisonError::into_inner);
    match *state {
        VideoPermission::Granted | VideoPermission::Unknown => true,
        VideoPermission::Reading | VideoPermission::Denied => false,
        VideoPermission::Unread => {
            *state = VideoPermission::Reading;
            log_transition(VideoPermission::Unread, VideoPermission::Reading);
            tauri::async_runtime::spawn(read_and_ask(
                app.clone(),
                Arc::clone(permission),
                log_id(),
            ));
            false
        }
    }
}

async fn read_and_ask(app: AppHandle, permission: Arc<Mutex<VideoPermission>>, log_id: String) {
    let answer = match app.try_state::<Arc<Permissions>>() {
        Some(permissions) => first_use_answer(&permissions).await,
        None => VideoPermission::Unknown,
    };
    *permission.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    log_transition(VideoPermission::Reading, answer);
    if answer == VideoPermission::Denied {
        notices::notify(
            &app,
            CaptureNotice::PermissionMissing(PermissionService::ScreenRecording),
            &log_id,
        );
    }
}

/// Reads Screen Recording, and asks for it when the user never answered. Only a first ask is
/// made: a repeat ask would open System Settings, which is the user's choice in the
/// Settings Recording pane.
async fn first_use_answer(permissions: &Permissions) -> VideoPermission {
    let read = match permissions.status(Permission::ScreenRecording).await {
        Ok(PermissionState::NotDetermined) => {
            match permissions.request(Permission::ScreenRecording).await {
                Ok(PermissionState::Granted) => return VideoPermission::Granted,
                Ok(
                    PermissionState::Denied
                    | PermissionState::NotDetermined
                    | PermissionState::Unknown,
                )
                | Err(_) => return VideoPermission::Unknown,
            }
        }
        other => other,
    };
    match read {
        Ok(PermissionState::Granted) => VideoPermission::Granted,
        Ok(PermissionState::Denied) => VideoPermission::Denied,
        Ok(PermissionState::NotDetermined | PermissionState::Unknown) | Err(_) => {
            VideoPermission::Unknown
        }
    }
}

fn log_transition(from: VideoPermission, to: VideoPermission) {
    tracing::info!(
        lifecycle.name = "video_permission",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "the huddle video permission changed state"
    );
}
