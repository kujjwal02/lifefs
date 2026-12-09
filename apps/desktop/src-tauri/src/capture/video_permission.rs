//! Screen Recording for the huddle video. The app reads it at launch and, when the user never
//! answered, asks macOS once, so the dialog shows while the user is at the Mac they just started
//! the app on, and the app is on the Screen Recording list before its first huddle. A huddle that
//! finds it unread reads it then. A denial posts one notification, at the first huddle after the
//! read, and no video starts. After an ask the answer is unknown, since macOS returns while its
//! prompt is still open; the video helper then reports a refusal itself. macOS applies a new
//! Screen Recording grant only to a relaunched app, so an answer is kept for the app's life.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lifefs_capture_supervisor::PermissionService;
use lifefs_permissions::{Permission, PermissionState, Permissions};
use tauri::{AppHandle, Manager as _};

use super::CaptureDriver;
use super::notices::{self, CaptureNotice};

/// What the app knows of Screen Recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VideoPermission {
    /// Neither launch nor a huddle has read it yet.
    Unread,
    /// A read, or the macOS prompt, is open. No video starts until it answers.
    Reading,
    Granted,
    /// No video can record, and no huddle has told the user yet.
    DeniedUntold,
    /// No video can record, and a huddle told the user.
    DeniedTold,
    /// The permission could not be read. The video helper reports its own denial.
    Unknown,
}

/// What one read of the permission found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadAnswer {
    Granted,
    Denied,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermissionEvent {
    /// Launch or a huddle starts the read.
    ReadStarted,
    Answered(ReadAnswer),
    /// A huddle posted the denial notice.
    DenialTold,
}

impl VideoPermission {
    const fn step(self, event: PermissionEvent) -> Self {
        match (self, event) {
            (Self::Unread, PermissionEvent::ReadStarted) => Self::Reading,
            (Self::Reading, PermissionEvent::Answered(ReadAnswer::Granted)) => Self::Granted,
            (Self::Reading, PermissionEvent::Answered(ReadAnswer::Denied)) => Self::DeniedUntold,
            (Self::Reading, PermissionEvent::Answered(ReadAnswer::Unknown)) => Self::Unknown,
            (Self::DeniedUntold, PermissionEvent::DenialTold) => Self::DeniedTold,
            // One read per app life, and one notice per denial.
            (Self::Unread, PermissionEvent::Answered(_) | PermissionEvent::DenialTold)
            | (Self::Reading, PermissionEvent::ReadStarted | PermissionEvent::DenialTold)
            | (
                Self::Granted | Self::DeniedTold | Self::Unknown,
                PermissionEvent::ReadStarted
                | PermissionEvent::Answered(_)
                | PermissionEvent::DenialTold,
            )
            | (Self::DeniedUntold, PermissionEvent::ReadStarted | PermissionEvent::Answered(_)) => {
                self
            }
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Reading => "reading",
            Self::Granted => "granted",
            Self::DeniedUntold => "denied_untold",
            Self::DeniedTold => "denied_told",
            Self::Unknown => "unknown",
        }
    }
}

/// Starts the launch read of Screen Recording. Call after the permission store is managed. With
/// call audio off no huddle video records, so nothing is asked.
pub fn ask_screen_recording_at_launch(app: &AppHandle) {
    let Some(driver) = app.try_state::<Arc<CaptureDriver>>() else {
        return;
    };
    let permission = &driver.video_permission;
    let mut state = permission.lock().unwrap_or_else(PoisonError::into_inner);
    match *state {
        VideoPermission::Unread => begin_read(app, permission, &mut state),
        VideoPermission::Reading
        | VideoPermission::Granted
        | VideoPermission::DeniedUntold
        | VideoPermission::DeniedTold
        | VideoPermission::Unknown => {}
    }
}

/// Whether the huddle video may start now. A huddle that finds the permission unread starts the
/// read off this thread and answers `false` until it is in. A denial reaches the user once, named
/// in the log by the log id of the huddle that met it.
pub(super) fn allows_video(
    app: &AppHandle,
    permission: &Arc<Mutex<VideoPermission>>,
    log_id: impl FnOnce() -> String,
) -> bool {
    let mut state = permission.lock().unwrap_or_else(PoisonError::into_inner);
    match *state {
        VideoPermission::Granted | VideoPermission::Unknown => true,
        VideoPermission::Reading | VideoPermission::DeniedTold => false,
        VideoPermission::DeniedUntold => {
            apply(&mut state, PermissionEvent::DenialTold);
            notices::notify(
                app,
                CaptureNotice::PermissionMissing(PermissionService::ScreenRecording),
                &log_id(),
            );
            false
        }
        VideoPermission::Unread => {
            begin_read(app, permission, &mut state);
            false
        }
    }
}

fn begin_read(
    app: &AppHandle,
    permission: &Arc<Mutex<VideoPermission>>,
    state: &mut MutexGuard<'_, VideoPermission>,
) {
    apply(state, PermissionEvent::ReadStarted);
    tauri::async_runtime::spawn(read_and_ask(app.clone(), Arc::clone(permission)));
}

fn apply(state: &mut MutexGuard<'_, VideoPermission>, event: PermissionEvent) {
    let from = **state;
    let to = from.step(event);
    if to != from {
        log_transition(from, to);
    }
    **state = to;
}

async fn read_and_ask(app: AppHandle, permission: Arc<Mutex<VideoPermission>>) {
    let answer = match app.try_state::<Arc<Permissions>>() {
        Some(permissions) => first_use_answer(&permissions).await,
        None => ReadAnswer::Unknown,
    };
    let mut state = permission.lock().unwrap_or_else(PoisonError::into_inner);
    apply(&mut state, PermissionEvent::Answered(answer));
}

/// Reads Screen Recording, and asks for it when the user never answered. Only a first ask is
/// made: a repeat ask would open System Settings, which is the user's choice in the
/// Settings Recording pane.
async fn first_use_answer(permissions: &Permissions) -> ReadAnswer {
    let read = match permissions.status(Permission::ScreenRecording).await {
        Ok(PermissionState::NotDetermined) => {
            match permissions.request(Permission::ScreenRecording).await {
                Ok(PermissionState::Granted) => return ReadAnswer::Granted,
                Ok(
                    PermissionState::Denied
                    | PermissionState::NotDetermined
                    | PermissionState::Unknown,
                )
                | Err(_) => return ReadAnswer::Unknown,
            }
        }
        other => other,
    };
    match read {
        Ok(PermissionState::Granted) => ReadAnswer::Granted,
        Ok(PermissionState::Denied) => ReadAnswer::Denied,
        Ok(PermissionState::NotDetermined | PermissionState::Unknown) | Err(_) => {
            ReadAnswer::Unknown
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
