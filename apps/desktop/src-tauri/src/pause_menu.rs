//! The tray's pause item: "Pause all sources" pauses every source the user can switch on this
//! Mac first, so the gates stop at once, and its label says when a switch went only part way.

use std::sync::{Arc, PoisonError};

use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;
use crate::source_switches::{SourceSwitches, SwitchReport, switchable};
use crate::tray::TrayMenu;

/// What the pause item says. It follows the switch log on this Mac, which the gates read, and
/// shows a pause or resume that went only part of the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseLabel {
    PauseAll,
    /// A pause or resume could not write the outbox, so nothing changed here.
    PauseFailed,
    ResumeAll,
    /// Capture is paused here; the server has not heard yet and is told when it answers.
    ResumeAllServerOwed,
    /// The server did not resume, so capture stays paused.
    ResumeFailed,
}

impl PauseLabel {
    const fn text(self) -> &'static str {
        match self {
            Self::PauseAll => "Pause all sources",
            Self::PauseFailed => "Pause all sources (the last switch failed on this Mac)",
            Self::ResumeAll => "Resume all sources",
            Self::ResumeAllServerOwed => "Resume all sources (paused here; server not told yet)",
            Self::ResumeFailed => "Resume all sources (resume failed: server unreachable)",
        }
    }

    const fn is_resume(self) -> bool {
        match self {
            Self::PauseAll | Self::PauseFailed => false,
            Self::ResumeAll | Self::ResumeAllServerOwed | Self::ResumeFailed => true,
        }
    }

    /// The label for the switch log now, after `report` when a switch just ran.
    #[must_use]
    pub fn of(switches: &SourceSwitches, report: Option<SwitchReport>) -> Self {
        if !switches.is_all_paused() {
            return match report {
                Some(SwitchReport::LocalWriteFailed) => Self::PauseFailed,
                Some(
                    SwitchReport::Done
                    | SwitchReport::PausedServerOwed
                    | SwitchReport::ResumeRefused,
                )
                | None => Self::PauseAll,
            };
        }
        match report {
            Some(SwitchReport::ResumeRefused | SwitchReport::LocalWriteFailed) => {
                Self::ResumeFailed
            }
            Some(SwitchReport::Done | SwitchReport::PausedServerOwed) | None => {
                if switches.is_server_owed() {
                    Self::ResumeAllServerOwed
                } else {
                    Self::ResumeAll
                }
            }
        }
    }
}

pub async fn toggle_pause(app: &AppHandle) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let label = *menu
        .pause_label
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(switches) = app.try_state::<Arc<SourceSwitches>>() else {
        return;
    };
    let server = app.state::<DesktopState>().server();
    // Every source the user can pause, not the server's list: a source with no connection row
    // yet must pause too, and a pause must apply with the server down.
    let sources: Vec<_> = switchable().collect();
    let report = if label.is_resume() {
        switches.resume(&sources, &server).await
    } else {
        switches.pause(&sources, &server).await
    };
    show_pause_label(app, PauseLabel::of(&switches, Some(report)));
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

/// Sets the pause item from the switch log, keeping a failed resume shown while capture is
/// still paused.
pub fn refresh_pause_label(app: &AppHandle) {
    let (Some(menu), Some(switches)) = (
        app.try_state::<TrayMenu>(),
        app.try_state::<Arc<SourceSwitches>>(),
    ) else {
        return;
    };
    let shown = *menu
        .pause_label
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let now = PauseLabel::of(&switches, None);
    let kept = match (shown, now) {
        (PauseLabel::ResumeFailed, PauseLabel::ResumeAll | PauseLabel::ResumeAllServerOwed) => {
            PauseLabel::ResumeFailed
        }
        (
            PauseLabel::PauseAll
            | PauseLabel::PauseFailed
            | PauseLabel::ResumeAll
            | PauseLabel::ResumeAllServerOwed
            | PauseLabel::ResumeFailed,
            _,
        ) => now,
    };
    show_pause_label(app, kept);
}

/// The settings pane's switch for one source. It goes through the same switch log as the tray,
/// so a pause stops the native host and the huddle reader before any server I/O.
///
/// # Errors
///
/// A `CommandError` that says which part of the switch did not happen.
#[tauri::command]
#[specta::specta]
pub async fn set_source_switch(
    app: AppHandle,
    source: String,
    is_paused: bool,
) -> Result<(), CommandError> {
    let source: SourceKind = source
        .parse()
        .map_err(|error: lifefs_core::UnknownVariant| CommandError::new(error.to_string()))?;
    let Some(switches) = app.try_state::<Arc<SourceSwitches>>() else {
        return Err(CommandError::new("The pause switches did not start."));
    };
    let server = app.state::<DesktopState>().server();
    let report = if is_paused {
        switches.pause(&[source], &server).await
    } else {
        switches.resume(&[source], &server).await
    };
    refresh_pause_label(&app);
    match report {
        SwitchReport::Done => Ok(()),
        SwitchReport::PausedServerOwed => Err(CommandError::new(
            "Paused on this Mac. The server could not be reached; the app tells it when it can.",
        )),
        SwitchReport::ResumeRefused => Err(CommandError::new(
            "The server could not be reached, so the source stays paused. Try again.",
        )),
        SwitchReport::LocalWriteFailed => Err(CommandError::new(
            "The app could not write the switch to its outbox, so nothing changed on this Mac.",
        )),
    }
}
