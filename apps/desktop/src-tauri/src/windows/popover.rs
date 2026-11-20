//! The tray popover: created hidden at start, shown under the menu bar icon, hidden when it loses
//! focus.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::utils::config::WindowEffectsConfig;
use tauri::window::{Effect, EffectState};
use tauri::{AppHandle, Manager as _, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_positioner::{Position, WindowExt as _};
use tauri_specta::Event as _;

use super::{TRAY, page};

/// The popover hides when it loses focus, which also happens when the icon is clicked to close
/// it. A click this soon after a hide is that same close, not a request to open again.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

/// Asks the popover to scroll to and highlight a note's row.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct FocusNote {
    pub meeting_id: String,
}

/// The popover's visibility, kept so the closing click is not read as an opening one.
#[derive(Debug, Clone, Copy)]
pub enum Popover {
    Shown,
    Hidden { since: Instant },
}

pub struct PopoverState(Mutex<Popover>);

impl Default for PopoverState {
    fn default() -> Self {
        Self(Mutex::new(Popover::Hidden {
            since: Instant::now()
                .checked_sub(REOPEN_GUARD)
                .unwrap_or_else(Instant::now),
        }))
    }
}

/// Creates the hidden popover at start, so its first open is instant.
///
/// # Errors
///
/// When the webview cannot be created.
pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, TRAY, page(TRAY, ""))
        .title("lifefs")
        .inner_size(340.0, 480.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .visible_on_all_workspaces(true)
        .effects(WindowEffectsConfig {
            // Liquid Glass as macOS draws menu bar popovers, with the popover material on
            // macOS 15 and older.
            effects: vec![Effect::LiquidGlassRegular, Effect::Popover],
            state: Some(EffectState::Active),
            radius: Some(14.0),
            color: None,
            interactive: false,
        })
        .build()?;
    Ok(())
}

fn tray_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(TRAY)
}

/// Opens the popover under the icon.
pub fn show_tray(app: &AppHandle) {
    let Some(window) = tray_window(app) else {
        return;
    };
    // The tray position is known only after the first click on the icon. A second launch or a
    // notification click before that puts the popover at the top right, where the icon sits.
    let placed = window
        .move_window(Position::TrayBottomCenter)
        .or_else(|_| window.move_window(Position::TopRight))
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus());
    activate(app);
    if placed.is_err() {
        tracing::warn!(
            error.kind = "window.show_failed",
            "could not show the tray popover"
        );
    }
    *app.state::<PopoverState>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Popover::Shown;
}

/// Opens the popover on a note's row, from a notification click.
pub fn show_note(app: &AppHandle, meeting_id: String) {
    show_tray(app);
    if let Some(window) = tray_window(app)
        && (FocusNote { meeting_id })
            .emit_to(app, window.label())
            .is_err()
    {
        tracing::debug!(
            error.kind = "window.event_failed",
            "could not tell the popover which note to show"
        );
    }
}

pub fn hide_tray(app: &AppHandle) {
    if let Some(window) = tray_window(app)
        && window.hide().is_err()
    {
        tracing::debug!(
            error.kind = "window.hide_failed",
            "could not hide the tray popover"
        );
    }
    *app.state::<PopoverState>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Popover::Hidden {
        since: Instant::now(),
    };
}

/// A click on the menu bar icon.
pub fn toggle_tray(app: &AppHandle) {
    let popover = *app
        .state::<PopoverState>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    match popover {
        Popover::Shown => hide_tray(app),
        Popover::Hidden { since } if since.elapsed() < REOPEN_GUARD => {}
        Popover::Hidden { .. } => show_tray(app),
    }
}

/// Brings lifefs to the front. A menu bar app is not activated by showing a window, and without
/// it the popover takes no keys and never sees the click elsewhere that closes it.
#[cfg(target_os = "macos")]
fn activate(app: &AppHandle) {
    let ran = app.run_on_main_thread(lifefs_desktop_macos::activate_app);
    if ran.is_err() {
        crate::log::debug(
            "window.activate_failed",
            "could not bring lifefs to the front",
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn activate(_app: &AppHandle) {}
