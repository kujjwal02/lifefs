//! Native notifications with click routing, lifted from mrec (`notifications.rs`, 0.2.19). A
//! click opens the tray popover on the note's row. Submission acceptance is not proof that a
//! banner showed: Focus and the user's settings decide that.

#[cfg(target_os = "macos")]
mod mac;

use std::time::Duration;

use tokio::sync::mpsc;

const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TITLE_BYTES: usize = 1024;
const MAX_BODY_BYTES: usize = 8192;
const MAX_MEETING_ID_CHARS: usize = 64;

/// The click target of the "update waits for the call" alert. A click on it opens the popover
/// without marking a row.
pub const UPDATE_ALERT_ID: &str = "lifefs-update";

/// One notification. `meeting_id` is where a click takes the tray.
#[derive(Debug, Clone)]
pub struct NoteAlert {
    pub title: String,
    pub body: String,
    pub meeting_id: String,
}

/// Clicked meeting ids, in click order. `None` once the native center is gone.
pub type Clicks = Option<mpsc::Receiver<String>>;

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("the notification is empty, too large or names an invalid meeting")]
    Invalid,
    #[error("macOS did not accept the notification")]
    Unavailable,
    #[error("the notification was not acknowledged in time")]
    Timeout,
}

impl NotifyError {
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Invalid => "notification.invalid",
            Self::Unavailable => "notification.unavailable",
            Self::Timeout => "notification.timeout",
        }
    }
}

/// Registers the click delegate. Call once in setup, before any notification is sent.
pub fn initialize(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    mac::initialize(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Hands the click receiver to its one owner.
#[must_use]
pub fn take_clicks(app: &tauri::AppHandle) -> Clicks {
    #[cfg(target_os = "macos")]
    return mac::take_clicks(app);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        None
    }
}

/// The next clicked meeting id. A click target that is no meeting id is skipped. Never returns
/// once the native center is gone.
pub async fn next_click(clicks: &mut Clicks) -> String {
    if let Some(receiver) = clicks {
        while let Some(target) = receiver.recv().await {
            if is_meeting_id(&target) {
                return target;
            }
        }
        *clicks = None;
    }
    std::future::pending().await
}

/// A meeting id as the server writes it: ASCII letters, digits, `-` and `_`.
#[must_use]
pub fn is_meeting_id(text: &str) -> bool {
    (1..=MAX_MEETING_ID_CHARS).contains(&text.len())
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn validate(alert: &NoteAlert) -> Result<(), NotifyError> {
    if alert.title.is_empty()
        || alert.title.len() > MAX_TITLE_BYTES
        || alert.body.len() > MAX_BODY_BYTES
        || !is_meeting_id(&alert.meeting_id)
    {
        return Err(NotifyError::Invalid);
    }
    Ok(())
}

/// Submits one notification.
///
/// # Errors
///
/// `NotifyError` when the alert is invalid or the OS does not accept it in 3 s.
pub async fn send(app: &tauri::AppHandle, alert: NoteAlert) -> Result<(), NotifyError> {
    validate(&alert)?;
    #[cfg(target_os = "macos")]
    let submitted = if mac::is_available(app) {
        mac::send(app, alert).await
    } else {
        fallback(app, alert).await
    };
    #[cfg(not(target_os = "macos"))]
    let submitted = fallback(app, alert).await;
    if let Err(error) = &submitted {
        // Never log the title, body or meeting id: titles are meeting names.
        tracing::warn!(error.kind = error.kind(), "notification submission failed");
    }
    submitted
}

/// The plugin's notification, for a build that runs outside the app bundle (`cargo tauri dev`).
/// It cannot route a click.
async fn fallback(app: &tauri::AppHandle, alert: NoteAlert) -> Result<(), NotifyError> {
    use tauri_plugin_notification::NotificationExt as _;
    let app = app.clone();
    let task = tokio::task::spawn_blocking(move || {
        app.notification()
            .builder()
            .title(alert.title)
            .body(alert.body)
            .show()
    });
    match tokio::time::timeout(SUBMISSION_TIMEOUT, task).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(_)) | Err(_)) => Err(NotifyError::Unavailable),
        Err(_) => Err(NotifyError::Timeout),
    }
}
