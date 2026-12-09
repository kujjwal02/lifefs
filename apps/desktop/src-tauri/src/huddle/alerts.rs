//! The huddle reader's notices the user can act on, as notifications in meeting-capture's words.
//! Captions off and an unreadable window stop the captions, so the detector feed tells those
//! with the other "No captions" notices (`notifications::call_notices`).

use tauri::AppHandle;

use crate::notifications::{self, NoteAlert};

/// What the reader tells the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HuddleAlert {
    /// The app lacks the Accessibility permission, so no huddle is read.
    PermissionMissing,
    /// The reader found only part of the huddle window. Once per huddle.
    PartlyRead { channel: String, reason: String },
    /// A layout profile file is invalid, so the built-in profiles read the window.
    LayoutInvalid { message: String },
}

impl HuddleAlert {
    /// The `error.kind` of the line logged with the notice.
    const fn kind(&self) -> &'static str {
        match self {
            Self::PermissionMissing => "huddle.permission_missing",
            Self::PartlyRead { .. } => "huddle.partly_read",
            Self::LayoutInvalid { .. } => "huddle.layout_invalid",
        }
    }

    fn note(self) -> NoteAlert {
        let (title, body, click_target) = match self {
            Self::PermissionMissing => (
                "Slack huddles need a permission".to_owned(),
                "Allow lifefs under Accessibility in System Settings, Privacy & Security, to \
                 read huddle captions."
                    .to_owned(),
                notifications::PERMISSIONS_ALERT_ID,
            ),
            Self::PartlyRead { channel, reason } => (
                "Slack huddle captions: partly read".to_owned(),
                format!("{channel}: {reason}"),
                notifications::CAPTURE_ALERT_ID,
            ),
            Self::LayoutInvalid { message } => (
                "Slack huddle captions".to_owned(),
                message,
                notifications::CAPTURE_ALERT_ID,
            ),
        };
        NoteAlert {
            title,
            body,
            click_target: click_target.to_owned(),
        }
    }
}

/// Logs the notice and submits its notification. The channel, the reason and the message stay
/// out of the log: they name people and conversations. `send` logs its own failure.
pub(super) fn notify(app: &AppHandle, alert: HuddleAlert) {
    crate::log::warn(alert.kind(), "a huddle reader notice reached the user");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        notifications::send(&app, alert.note()).await.ok();
    });
}
