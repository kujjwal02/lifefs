//! The menu's pause rows: "Pause all sources" pauses every source the user can switch on this
//! Mac first, so the gates stop at once, and its label says when a switch went only part way. A
//! row in the Sources submenu switches one source the same way.

use std::sync::Arc;

use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;
use crate::source_switches::{SourceSwitches, SwitchReport, switchable};
use crate::tray::model::SwitchTo;
use crate::tray::{self, Rebuild};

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
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::PauseAll => "Pause all sources",
            Self::PauseFailed => "Pause all sources (the last switch failed on this Mac)",
            Self::ResumeAll => "Resume all sources",
            Self::ResumeAllServerOwed => "Resume all sources (paused here; server not told yet)",
            Self::ResumeFailed => "Resume all sources (resume failed: server unreachable)",
        }
    }

    pub(crate) const fn is_resume(self) -> bool {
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

/// Pauses or resumes every source the user can switch. `to` comes from the row the user clicked,
/// not from the state now, so a stale row never does the opposite of its label.
pub async fn switch_all(app: &AppHandle, to: SwitchTo) {
    let Some(switches) = app.try_state::<Arc<SourceSwitches>>() else {
        return;
    };
    let server = app.state::<DesktopState>().server();
    // Every source the user can pause, not the server's list: a source with no connection row
    // yet must pause too, and a pause must apply with the server down.
    let sources: Vec<_> = switchable().collect();
    let report = match to {
        SwitchTo::Pause => switches.pause(&sources, &server).await,
        SwitchTo::Resume => switches.resume(&sources, &server).await,
    };
    show_switches(
        app,
        &switches,
        PauseLabel::of(&switches, Some(report)),
        Rebuild::WhenChanged,
    );
}

/// Pauses or resumes one source from its row in the Sources submenu.
pub async fn switch_source(app: &AppHandle, source: SourceKind, to: SwitchTo) {
    let report = switch_one(app, source, to).await;
    if !matches!(report, Some(SwitchReport::Done)) {
        tracing::warn!(
            error.kind = "tray.source_switch_failed",
            source.kind = %source,
            "a source switch from the menu did not fully apply"
        );
    }
}

/// Switches one source through the switch log, then shows the result in the menu. `None` when
/// the switches did not start.
async fn switch_one(app: &AppHandle, source: SourceKind, to: SwitchTo) -> Option<SwitchReport> {
    let switches = app.try_state::<Arc<SourceSwitches>>()?;
    let server = app.state::<DesktopState>().server();
    let report = match to {
        SwitchTo::Pause => switches.pause(&[source], &server).await,
        SwitchTo::Resume => switches.resume(&[source], &server).await,
    };
    show_switches(app, &switches, kept_label(app, &switches), Rebuild::Always);
    Some(report)
}

/// Shows the pause item and the sources paused on this Mac.
fn show_switches(app: &AppHandle, switches: &SourceSwitches, label: PauseLabel, rebuild: Rebuild) {
    let paused_here = switchable()
        .filter(|source| switches.is_paused(*source))
        .collect();
    tray::update(app, rebuild, |state| {
        state.pause = label;
        state.paused_here = paused_here;
    });
}

/// The label for the switch log now, keeping a failed resume shown while capture is still
/// paused.
fn kept_label(app: &AppHandle, switches: &SourceSwitches) -> PauseLabel {
    let now = PauseLabel::of(switches, None);
    let Some(shown) = tray::state(app).map(|state| state.pause) else {
        return now;
    };
    match (shown, now) {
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
    }
}

/// Shows the switch log in the menu.
pub fn refresh(app: &AppHandle) {
    let Some(switches) = app.try_state::<Arc<SourceSwitches>>() else {
        return;
    };
    show_switches(
        app,
        &switches,
        kept_label(app, &switches),
        Rebuild::WhenChanged,
    );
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
    let to = if is_paused {
        SwitchTo::Pause
    } else {
        SwitchTo::Resume
    };
    let Some(report) = switch_one(&app, source, to).await else {
        return Err(CommandError::new("The pause switches did not start."));
    };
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
