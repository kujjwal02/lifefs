//! The menu's pause rows and the settings pane's pause switch for Meet and Slack huddles. A
//! pause stops new calls from starting; a call already recording goes on to its end (decision
//! 72). "Pause all sources" pauses both; a row in the Sources submenu pauses one.

use std::sync::Arc;

use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _, State};

use crate::commands::CommandError;
use crate::device_pauses::{DevicePauses, DeviceSource, PauseWriteFailed};
use crate::tray::model::SwitchTo;
use crate::tray::{self, Rebuild};

/// What the pause item says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseLabel {
    PauseAll,
    /// The last pause or resume could not write the outbox, so nothing changed on this Mac.
    PauseFailed,
    ResumeAll,
    ResumeFailed,
}

impl PauseLabel {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::PauseAll => "Pause all sources",
            Self::PauseFailed => "Pause all sources (the last switch failed on this Mac)",
            Self::ResumeAll => "Resume all sources",
            Self::ResumeFailed => "Resume all sources (the last switch failed on this Mac)",
        }
    }

    pub(crate) const fn is_resume(self) -> bool {
        match self {
            Self::PauseAll | Self::PauseFailed => false,
            Self::ResumeAll | Self::ResumeFailed => true,
        }
    }

    const fn is_failed(self) -> bool {
        match self {
            Self::PauseFailed | Self::ResumeFailed => true,
            Self::PauseAll | Self::ResumeAll => false,
        }
    }

    /// The label for the pauses now. `is_failed` says the last switch did not write.
    #[must_use]
    pub fn of(pauses: &DevicePauses, is_failed: bool) -> Self {
        match (pauses.is_all_paused(), is_failed) {
            (false, false) => Self::PauseAll,
            (false, true) => Self::PauseFailed,
            (true, false) => Self::ResumeAll,
            (true, true) => Self::ResumeFailed,
        }
    }
}

/// Pauses or resumes new calls from every device source. `to` comes from the row the user
/// clicked, not from the state now, so a stale row never does the opposite of its label.
pub async fn switch_all(app: &AppHandle, to: SwitchTo) {
    let Some(pauses) = app.try_state::<Arc<DevicePauses>>() else {
        return;
    };
    let set = pauses.set(&DeviceSource::ALL, is_pause(to)).await;
    show_pauses(app, &pauses, set.is_err(), Rebuild::WhenChanged);
}

/// Pauses or resumes one device source from its row in the Sources submenu.
pub async fn switch_source(app: &AppHandle, source: SourceKind, to: SwitchTo) {
    let (Some(device), Some(pauses)) = (
        DeviceSource::of(source),
        app.try_state::<Arc<DevicePauses>>(),
    ) else {
        return;
    };
    let set = pauses.set(&[device], is_pause(to)).await;
    show_pauses(app, &pauses, set.is_err(), Rebuild::Always);
}

const fn is_pause(to: SwitchTo) -> bool {
    match to {
        SwitchTo::Pause => true,
        SwitchTo::Resume => false,
    }
}

/// Shows the pause item and the sources paused on this Mac.
fn show_pauses(app: &AppHandle, pauses: &DevicePauses, is_failed: bool, rebuild: Rebuild) {
    let label = PauseLabel::of(pauses, is_failed);
    let paused_here = paused_kinds(pauses).collect();
    tray::update(app, rebuild, |state| {
        state.pause = label;
        state.paused_here = paused_here;
    });
}

fn paused_kinds(pauses: &DevicePauses) -> impl Iterator<Item = SourceKind> + '_ {
    DeviceSource::ALL
        .into_iter()
        .filter(|source| pauses.is_paused(*source))
        .map(DeviceSource::kind)
}

/// Shows the pauses in the menu, keeping a failed switch shown until the next one.
pub fn refresh(app: &AppHandle) {
    let Some(pauses) = app.try_state::<Arc<DevicePauses>>() else {
        return;
    };
    let is_failed = tray::state(app).is_some_and(|state| state.pause.is_failed());
    show_pauses(app, &pauses, is_failed, Rebuild::WhenChanged);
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
    show_pauses(&app, &pauses, set.is_err(), Rebuild::Always);
    set.map_err(|PauseWriteFailed| {
        CommandError::new(
            "The app could not write the pause to its outbox, so nothing changed on this Mac.",
        )
    })
}

/// The device sources paused on this Mac, for the Settings source rows. Tauri refuses the call
/// when the outbox did not open, since the pauses then never started.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their `State` by value.
pub fn paused_device_sources(pauses: State<'_, Arc<DevicePauses>>) -> Vec<String> {
    paused_kinds(&pauses).map(|kind| kind.to_string()).collect()
}
