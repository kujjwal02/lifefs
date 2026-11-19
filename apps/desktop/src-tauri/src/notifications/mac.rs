//! Apple's notification center through `lifefs_desktop_macos`, held in Tauri state.

use std::sync::{Mutex, PoisonError};

use lifefs_desktop_macos::{Alert, NotificationCenter};
use tauri::Manager as _;
use tokio::sync::mpsc;

use super::{Clicks, NoteAlert, NotifyError, SUBMISSION_TIMEOUT};

struct Notifications {
    center: Option<NotificationCenter>,
    clicks: Mutex<Clicks>,
}

pub(super) fn initialize(app: &tauri::AppHandle) {
    let (sender, receiver) = mpsc::channel(16);
    // A `cargo tauri dev` binary has no app bundle and uses the plugin's notification instead.
    let center = NotificationCenter::register(&app.config().identifier, sender);
    if center.is_none() {
        tracing::info!("notifications cannot route clicks outside the app bundle");
    }
    app.manage(Notifications {
        center,
        clicks: Mutex::new(Some(receiver)),
    });
}

pub(super) fn is_available(app: &tauri::AppHandle) -> bool {
    app.try_state::<Notifications>()
        .is_some_and(|state| state.center.is_some())
}

pub(super) fn take_clicks(app: &tauri::AppHandle) -> Clicks {
    app.try_state::<Notifications>()?
        .clicks
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

pub(super) async fn send(app: &tauri::AppHandle, alert: NoteAlert) -> Result<(), NotifyError> {
    let state = app.state::<Notifications>();
    let Some(center) = state.center.as_ref() else {
        return Err(NotifyError::Unavailable);
    };
    let submitted = center.submit(Alert {
        title: &alert.title,
        body: &alert.body,
        click_target: &alert.click_target,
    });
    match tokio::time::timeout(SUBMISSION_TIMEOUT, submitted).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(NotifyError::Unavailable),
        Err(_) => Err(NotifyError::Timeout),
    }
}
