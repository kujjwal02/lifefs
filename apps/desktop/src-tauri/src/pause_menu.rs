//! The tray's pause item and the settings pane's pause switch for Meet and Slack huddles. A pause
//! stops new calls from starting; a call already recording goes on to its end (decision 72).

use std::sync::{Arc, PoisonError};

use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _, State};

use crate::commands::CommandError;
use crate::device_pauses::{DevicePauses, DeviceSource};
use crate::tray::TrayMenu;

/// What the pause item says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseLabel {
    PauseNewCalls,
    /// The last pause or resume could not write the outbox, so nothing changed on this Mac.
    PauseFailed,
    ResumeNewCalls,
    ResumeFailed,
}

impl PauseLabel {
    const fn text(self) -> &'static str {
        match self {
            Self::PauseNewCalls => "Pause new calls",
            Self::PauseFailed => "Pause new calls (the last switch failed on this Mac)",
            Self::ResumeNewCalls => "Resume new calls",
            Self::ResumeFailed => "Resume new calls (the last switch failed on this Mac)",
        }
    }

    const fn is_resume(self) -> bool {
        match self {
            Self::PauseNewCalls | Self::PauseFailed => false,
            Self::ResumeNewCalls | Self::ResumeFailed => true,
        }
    }

    /// The label for the pauses now. `is_failed` says the last switch did not write.
    #[must_use]
    pub fn of(pauses: &DevicePauses, is_failed: bool) -> Self {
        match (pauses.is_all_paused(), is_failed) {
            (false, false) => Self::PauseNewCalls,
            (false, true) => Self::PauseFailed,
            (true, false) => Self::ResumeNewCalls,
            (true, true) => Self::ResumeFailed,
        }
    }
}

pub async fn toggle_pause(app: &AppHandle) {
    let (Some(menu), Some(pauses)) = (
        app.try_state::<TrayMenu>(),
        app.try_state::<Arc<DevicePauses>>(),
    ) else {
        return;
    };
    let label = *menu
        .pause_label
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let set = pauses.set(&DeviceSource::ALL, !label.is_resume()).await;
    show_pause_label(app, PauseLabel::of(&pauses, set.is_err()));
}

/// Sets the pause item.
pub fn show_pause_label(app: &AppHandle, label: PauseLabel) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    *menu
        .pause_label
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = label;
    if menu.pause.set_text(label.text()).is_err() {
        crate::log::debug(
            "tray.menu_update_failed",
            "could not relabel the pause item",
        );
    }
}

/// The settings pane's pause switch for one device source. A cloud source pauses on the server.
///
/// # Errors
///
/// A `CommandError` for a source this Mac does not pause, or a pause the outbox did not store.
#[tauri::command]
#[specta::specta]
pub async fn set_device_pause(
    app: AppHandle,
    source: String,
    is_paused: bool,
) -> Result<(), CommandError> {
    let kind: SourceKind = source
        .parse()
        .map_err(|error: lifefs_core::UnknownVariant| CommandError::new(error.to_string()))?;
    let Some(device) = DeviceSource::of(kind) else {
        return Err(CommandError::new(format!(
            "source: {source} is not paused on this Mac; valid options are meet, slack-huddle"
        )));
    };
    let Some(pauses) = app.try_state::<Arc<DevicePauses>>() else {
        return Err(CommandError::new("The pause switches did not start."));
    };
    let set = pauses.set(&[device], is_paused).await;
    show_pause_label(&app, PauseLabel::of(&pauses, set.is_err()));
    set.map_err(|_| {
        CommandError::new(
            "The app could not write the pause to its outbox, so nothing changed on this Mac.",
        )
    })
}

/// The device sources paused on this Mac, for the Settings and tray source rows. Tauri refuses
/// the call when the outbox did not open, since the pauses then never started.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their `State` by value.
pub fn paused_device_sources(pauses: State<'_, Arc<DevicePauses>>) -> Vec<String> {
    DeviceSource::ALL
        .into_iter()
        .filter(|source| pauses.is_paused(*source))
        .map(|source| source.kind().to_string())
        .collect()
}
