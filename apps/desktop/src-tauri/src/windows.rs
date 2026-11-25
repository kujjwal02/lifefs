//! The app's windows: the main window, Settings and the dev inspector. lifefs has no Dock icon
//! (P2-7). The main window, Settings and the inspector are normal windows with a Dock icon while one is open;
//! closing the last returns lifefs to the menu bar.

pub mod main_draft;
mod main_window;

pub use self::main_draft::MainDraft;

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Manager as _, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_specta::Event as _;

pub use main_window::{MainTarget, PendingMainView, ShowMainView, is_app_origin, open_main};
pub const SETTINGS: &str = "settings";
pub const INSPECTOR: &str = "inspector";
pub const MAIN: &str = "main";

/// Dev builds pass `LIFEFS_UI_SCENARIO` to the webview, which then shows mock data.
const SCENARIO_VARIABLE: &str = "LIFEFS_UI_SCENARIO";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsPane {
    Setup,
    Accounts,
    Recording,
    Notes,
    Storage,
    General,
    Advanced,
}

impl SettingsPane {
    pub const ALL: [Self; 7] = [
        Self::Setup,
        Self::Accounts,
        Self::Recording,
        Self::Notes,
        Self::Storage,
        Self::General,
        Self::Advanced,
    ];

    /// The pane's name in the page's query string, the launch flag and menu item ids. It matches
    /// the serde name, which the webview reads back.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Accounts => "accounts",
            Self::Recording => "recording",
            Self::Notes => "notes",
            Self::Storage => "storage",
            Self::General => "general",
            Self::Advanced => "advanced",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|pane| pane.name() == name)
    }
}

/// Asks an open Settings window to show a pane.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowSettingsPane {
    pub pane: SettingsPane,
}

/// Asks an open inspector to select a job.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowInspectorJob {
    /// The job number as text: TypeScript numbers lose the top of a 64-bit id.
    pub job_id: String,
}

fn page(window: &str, extra: &str) -> WebviewUrl {
    let scenario = if cfg!(debug_assertions) {
        std::env::var(SCENARIO_VARIABLE)
            .map_or_else(|_| String::new(), |name| format!("&scenario={name}"))
    } else {
        String::new()
    };
    WebviewUrl::App(format!("index.html?window={window}{extra}{scenario}").into())
}

/// What a second launch opens: Settings for `--settings [<pane>]`, where `<pane>` is a
/// `SettingsPane` name, else the main window.
pub fn open_for_launch(app: &AppHandle, arguments: &[String]) {
    let Some(flag) = arguments
        .iter()
        .position(|argument| argument == "--settings")
    else {
        open_main(app, MainTarget::Today);
        return;
    };
    match arguments
        .get(flag + 1)
        .map(|name| SettingsPane::named(name))
    {
        Some(Some(pane)) => open_settings(app, pane),
        None => open_settings(app, SettingsPane::General),
        Some(None) => {
            crate::log::warn(
                "launch.unknown_pane",
                "a second launch asked for an unknown Settings pane",
            );
            open_settings(app, SettingsPane::General);
        }
    }
}

/// Opens Settings on a pane, or brings the open window forward on it.
pub fn open_settings(app: &AppHandle, pane: SettingsPane) {
    let pane_query = format!("&pane={}", pane.name());
    if let Some(window) = app.get_webview_window(SETTINGS) {
        if (ShowSettingsPane { pane }).emit_to(app, SETTINGS).is_err() {
            tracing::debug!(
                error.kind = "window.event_failed",
                "could not switch the Settings pane"
            );
        }
        focus(app, &window);
        return;
    }
    let built = WebviewWindowBuilder::new(app, SETTINGS, page(SETTINGS, &pane_query))
        .title("lifefs Settings")
        .inner_size(760.0, 600.0)
        .min_inner_size(640.0, 420.0)
        .center()
        .build();
    open_regular(app, SETTINGS, built);
}

/// Opens the dev inspector, on a job when a failed-job notification was clicked. An open window
/// is told to select the job instead.
pub fn open_inspector(app: &AppHandle, job_id: Option<i64>) {
    if let Some(window) = app.get_webview_window(INSPECTOR) {
        if let Some(job_id) = job_id
            && (ShowInspectorJob {
                job_id: job_id.to_string(),
            })
            .emit_to(app, INSPECTOR)
            .is_err()
        {
            tracing::debug!(
                error.kind = "window.event_failed",
                "could not tell the inspector which job to show"
            );
        }
        focus(app, &window);
        return;
    }
    let job_query = job_id.map_or_else(String::new, |job_id| format!("&job={job_id}"));
    let built = WebviewWindowBuilder::new(app, INSPECTOR, page(INSPECTOR, &job_query))
        .title("Dev inspector")
        .inner_size(1120.0, 720.0)
        .min_inner_size(820.0, 520.0)
        .center()
        .build();
    open_regular(app, INSPECTOR, built);
}

/// Focuses the built window. A build fails when a second call built the same label first; that
/// window is focused instead.
fn open_regular(app: &AppHandle, label: &str, built: tauri::Result<WebviewWindow>) {
    match built {
        Ok(window) => focus(app, &window),
        // The error's text may hold the page URL, which names the call, so it stays out of the log.
        Err(_) => {
            if let Some(window) = app.get_webview_window(label) {
                focus(app, &window);
            } else {
                tracing::error!(
                    error.kind = "window.create_failed",
                    "could not open a window"
                );
            }
        }
    }
}

fn focus(app: &AppHandle, window: &WebviewWindow) {
    set_dock_icon(app, true);
    // `show` alone leaves a minimised window in the Dock.
    let shown = window
        .unminimize()
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus());
    if shown.is_err() {
        tracing::debug!(
            error.kind = "window.focus_failed",
            "could not focus a window"
        );
    }
}

#[cfg(target_os = "macos")]
fn set_dock_icon(app: &AppHandle, is_shown: bool) {
    let policy = if is_shown {
        tauri::ActivationPolicy::Regular
    } else {
        tauri::ActivationPolicy::Accessory
    };
    if app.set_activation_policy(policy).is_err() {
        tracing::debug!(
            error.kind = "window.policy_failed",
            "could not change the Dock icon"
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn set_dock_icon(_app: &AppHandle, _is_shown: bool) {}

/// Asks before the main window closes with an unsaved draft, stops its Ask turns when it does
/// close, and hides the Dock icon when the last normal window closes.
pub fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label();
    if label == MAIN
        && let WindowEvent::CloseRequested { api, .. } = event
    {
        match main_draft::on_leave(app, main_draft::Leave::CloseWindow) {
            main_draft::LeaveAnswer::GoOn => crate::ask_turns::stop_on_close(app),
            main_draft::LeaveAnswer::Asking => api.prevent_close(),
        }
    }
    if let WindowEvent::Destroyed = event {
        if label == MAIN {
            main_draft::forget(app);
        }
        let is_other_open = [SETTINGS, INSPECTOR, MAIN]
            .into_iter()
            .filter(|other| *other != label)
            .any(|other| app.get_webview_window(other).is_some());
        if !is_other_open {
            set_dock_icon(app, false);
        }
    }
}
