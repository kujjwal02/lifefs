//! Native notifications with click routing, lifted from mrec (`notifications.rs`, 0.2.19). A
//! click opens the main window on the note's meeting, the menu bar menu for an update, or the
//! inspector on a failed job. Submission acceptance is not proof that a banner showed: Focus and
//! the user's settings decide that.

#[expect(
    dead_code,
    reason = "setup starts it once the detectors stream manages the DetectorFeed"
)]
pub mod call_notices;
pub mod clicks;
#[cfg(target_os = "macos")]
mod mac;
pub mod reminders;

use std::time::Duration;

use tokio::sync::mpsc;

const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TITLE_BYTES: usize = 1024;
const MAX_BODY_BYTES: usize = 8192;
const MAX_CLICK_TARGET_CHARS: usize = 64;
/// The click target of a failed-job alert is this prefix and the job number.
const JOB_TARGET_PREFIX: &str = "inspector-job-";

/// The click target of the "update waits for the call" alert. A click on it opens the menu bar
/// menu, which offers the update.
pub const UPDATE_ALERT_ID: &str = "lifefs-update";

/// The click target of a calendar reminder. Each submission gets its own request identifier
/// (`NotificationCenter::submit`), so two reminders never replace each other.
pub const REMINDER_ALERT_ID: &str = "lifefs-reminder";

/// The click target of a call job that waits for the owner. A click opens Setup, which lists
/// the job and its Try again. Notifications already in Notification Center carry this value,
/// so it does not follow the pane's name.
pub const CALL_JOB_ALERT_ID: &str = "lifefs-local-models";

/// The click target of a capture or call notice, such as a silent call or captions that stopped.
/// A click opens the menu bar menu,
/// whose first row shows the live call.
pub const CAPTURE_ALERT_ID: &str = "lifefs-capture";

/// The click target of a missing-permission notice. A click opens Settings on the Recording
/// pane.
pub const PERMISSIONS_ALERT_ID: &str = "lifefs-permissions";

/// One notification. `click_target` is where a click goes: a meeting id, [`UPDATE_ALERT_ID`],
/// [`REMINDER_ALERT_ID`], [`CALL_JOB_ALERT_ID`], [`CAPTURE_ALERT_ID`],
/// [`PERMISSIONS_ALERT_ID`] or [`job_target`].
#[derive(Debug, Clone)]
pub struct NoteAlert {
    pub title: String,
    pub body: String,
    pub click_target: String,
}

/// What a click on a notification opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Click {
    /// The menu bar menu.
    Update,
    /// A calendar reminder: the menu bar menu, whose first row shows the live call or its absence.
    Reminder,
    /// Settings, on Setup, which lists each call job that needs the owner.
    CallJobSettings,
    /// A capture notice: the menu bar menu, whose first row shows the live call.
    Capture,
    /// Settings, on the call audio row of the Recording pane.
    PermissionSettings,
    /// The main window, on this meeting.
    Note { meeting_id: String },
    /// The inspector, on this job.
    Job { job_id: i64 },
}

/// The click target of a failed-job alert.
#[must_use]
pub fn job_target(job_id: i64) -> String {
    format!("{JOB_TARGET_PREFIX}{job_id}")
}

fn parse_click(target: String) -> Click {
    match target.as_str() {
        UPDATE_ALERT_ID => return Click::Update,
        REMINDER_ALERT_ID => return Click::Reminder,
        CALL_JOB_ALERT_ID => return Click::CallJobSettings,
        CAPTURE_ALERT_ID => return Click::Capture,
        PERMISSIONS_ALERT_ID => return Click::PermissionSettings,
        _ => {}
    }
    match target
        .strip_prefix(JOB_TARGET_PREFIX)
        .and_then(|number| number.parse().ok())
    {
        Some(job_id) => Click::Job { job_id },
        None => Click::Note { meeting_id: target },
    }
}

/// Clicked meeting ids, in click order. `None` once the native center is gone.
pub type Clicks = Option<mpsc::Receiver<String>>;

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("the notification is empty, too large or has an invalid click target")]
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

/// The next click. A target outside the id alphabet is skipped. Never returns once the native
/// center is gone.
pub async fn next_click(clicks: &mut Clicks) -> Click {
    if let Some(receiver) = clicks {
        while let Some(target) = receiver.recv().await {
            if is_click_target(&target) {
                return parse_click(target);
            }
        }
        *clicks = None;
    }
    std::future::pending().await
}

/// A meeting id as the server writes it, or a job target: ASCII letters, digits, `-` and `_`.
#[must_use]
pub fn is_click_target(text: &str) -> bool {
    (1..=MAX_CLICK_TARGET_CHARS).contains(&text.len())
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn validate(alert: &NoteAlert) -> Result<(), NotifyError> {
    if alert.title.is_empty()
        || alert.title.len() > MAX_TITLE_BYTES
        || alert.body.len() > MAX_BODY_BYTES
        || !is_click_target(&alert.click_target)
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
        // Never log the title, body or click target: titles are meeting names.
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
