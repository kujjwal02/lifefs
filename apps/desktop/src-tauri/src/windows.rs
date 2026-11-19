//! The app's windows: the tray popover, the main window, Settings and the dev inspector. lifefs has no Dock icon
//! (P2-7). The main window, Settings and the inspector are normal windows with a Dock icon while one is open;
//! closing the last returns lifefs to the menu bar.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::utils::config::WindowEffectsConfig;
use tauri::window::{Effect, EffectState};
use tauri::{
    AppHandle, Manager as _, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_positioner::{Position, WindowExt as _};
use tauri_specta::Event as _;

use crate::main_view_ids::{CallFolderName, MeetingId};

pub const TRAY: &str = "tray";
pub const SETTINGS: &str = "settings";
pub const INSPECTOR: &str = "inspector";
pub const MAIN: &str = "main";

/// The popover hides when it loses focus, which also happens when the icon is clicked to close
/// it. A click this soon after a hide is that same close, not a request to open again.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

/// Dev builds pass `LIFEFS_UI_SCENARIO` to the webview, which then shows mock data.
const SCENARIO_VARIABLE: &str = "LIFEFS_UI_SCENARIO";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SettingsPane {
    General,
    Sources,
    Permissions,
    Speech,
}

/// Asks an open Settings window to show a pane.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowSettingsPane {
    pub pane: SettingsPane,
}

/// Asks the popover to scroll to and highlight a note's row.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct FocusNote {
    pub meeting_id: String,
}

/// Asks an open inspector to select a job.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowInspectorJob {
    /// The job number as text: TypeScript numbers lose the top of a 64-bit id.
    pub job_id: String,
}

/// What the main window shows. A media link names a call folder; the page finds its meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum MainTarget {
    Today,
    Meetings,
    People,
    Meeting {
        meeting_id: MeetingId,
        at_ms: u32,
    },
    Call {
        folder_name: CallFolderName,
        at_ms: u32,
    },
}

/// The view the main window was last asked to show and has not read yet. An event sent while the
/// page loads has no listener, so the page reads its target from here when it mounts and on
/// each `ShowMainView`.
#[derive(Default)]
pub struct PendingMainView(Mutex<Option<MainTarget>>);

impl PendingMainView {
    fn set(&self, target: MainTarget) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(target);
    }

    /// The pending target, which is then no longer pending.
    pub fn take(&self) -> Option<MainTarget> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Asks an open main window to show a view.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowMainView {
    pub target: MainTarget,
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

fn page(window: &str, extra: &str) -> WebviewUrl {
    let scenario = if cfg!(debug_assertions) {
        std::env::var(SCENARIO_VARIABLE)
            .map_or_else(|_| String::new(), |name| format!("&scenario={name}"))
    } else {
        String::new()
    };
    WebviewUrl::App(format!("index.html?window={window}{extra}{scenario}").into())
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

/// What a second launch opens: Settings for `--settings [general|sources]`, else the popover.
pub fn open_for_launch(app: &AppHandle, arguments: &[String]) {
    let Some(flag) = arguments
        .iter()
        .position(|argument| argument == "--settings")
    else {
        show_tray(app);
        return;
    };
    match arguments.get(flag + 1).map(String::as_str) {
        Some("sources") => open_settings(app, SettingsPane::Sources),
        Some("permissions") => open_settings(app, SettingsPane::Permissions),
        Some("speech") => open_settings(app, SettingsPane::Speech),
        Some("general") | None => open_settings(app, SettingsPane::General),
        Some(_) => {
            crate::log::warn(
                "launch.unknown_pane",
                "a second launch asked for an unknown Settings pane",
            );
            open_settings(app, SettingsPane::General);
        }
    }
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

/// Opens Settings on a pane, or brings the open window forward on it.
pub fn open_settings(app: &AppHandle, pane: SettingsPane) {
    hide_tray(app);
    let pane_query = match pane {
        SettingsPane::General => "&pane=general",
        SettingsPane::Sources => "&pane=sources",
        SettingsPane::Permissions => "&pane=permissions",
        SettingsPane::Speech => "&pane=speech",
    };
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
    let built = WebviewWindowBuilder::new(app, SETTINGS, page(SETTINGS, pane_query))
        .title("lifefs Settings")
        .inner_size(760.0, 600.0)
        .min_inner_size(640.0, 420.0)
        .center()
        .build();
    open_regular(app, built);
}

/// Opens the dev inspector, on a job when a failed-job notification was clicked. An open window
/// is told to select the job instead.
pub fn open_inspector(app: &AppHandle, job_id: Option<i64>) {
    hide_tray(app);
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
    open_regular(app, built);
}

/// The query the main window's page reads its first view from. Ids and folder names go through
/// the URL serialiser, so a name with `&` or a space stays one value.
fn main_query(target: &MainTarget) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    match target {
        MainTarget::Today => query.append_pair("view", "today"),
        MainTarget::Meetings => query.append_pair("view", "meetings"),
        MainTarget::People => query.append_pair("view", "people"),
        MainTarget::Meeting { meeting_id, at_ms } => query
            .append_pair("view", "meeting")
            .append_pair("meeting", meeting_id.as_str())
            .append_pair("at", &at_ms.to_string()),
        MainTarget::Call { folder_name, at_ms } => query
            .append_pair("view", "call")
            .append_pair("folder", folder_name.as_str())
            .append_pair("at", &at_ms.to_string()),
    };
    format!("&{}", query.finish())
}

/// Opens the main window on a view, or brings the open window forward on it.
pub fn open_main(app: &AppHandle, target: MainTarget) {
    hide_tray(app);
    // Stored before the event: a page that is still loading reads it when it mounts.
    app.state::<PendingMainView>().set(target.clone());
    if let Some(window) = app.get_webview_window(MAIN) {
        if (ShowMainView { target }).emit_to(app, MAIN).is_err() {
            tracing::debug!(
                error.kind = "window.event_failed",
                "could not switch the main window's view"
            );
        }
        focus(app, &window);
        return;
    }
    let built = WebviewWindowBuilder::new(app, MAIN, page(MAIN, &main_query(&target)))
        .title("lifefs")
        .inner_size(1180.0, 760.0)
        .min_inner_size(860.0, 540.0)
        .center()
        // The media protocol trusts the main window by label, so the window must never hold a
        // page from another origin.
        .on_navigation({
            let app = app.clone();
            move |url| {
                let is_app_page = is_app_origin(&app, url);
                if !is_app_page {
                    crate::log::warn(
                        "window.navigation_refused",
                        "the main window refused to load a page from another origin",
                    );
                }
                is_app_page
            }
        })
        .build();
    open_regular(app, built);
}

/// Whether a URL is a page of this app: `tauri://localhost`, or the dev server in a debug build.
pub fn is_app_origin(app: &AppHandle, url: &url::Url) -> bool {
    let is_bundled_page = url.scheme() == "tauri" && url.host_str() == Some("localhost");
    let is_dev_page = cfg!(debug_assertions)
        && app.config().build.dev_url.as_ref().is_some_and(|dev_url| {
            url.scheme() == dev_url.scheme()
                && url.host_str() == dev_url.host_str()
                && url.port_or_known_default() == dev_url.port_or_known_default()
        });
    is_bundled_page || is_dev_page
}

fn open_regular(app: &AppHandle, built: tauri::Result<WebviewWindow>) {
    if let Ok(window) = built {
        focus(app, &window);
    } else {
        tracing::error!(
            error.kind = "window.create_failed",
            "could not open a window"
        );
    }
}

fn focus(app: &AppHandle, window: &WebviewWindow) {
    set_dock_icon(app, true);
    if window.show().and_then(|()| window.set_focus()).is_err() {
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

#[cfg(not(target_os = "macos"))]
fn set_dock_icon(_app: &AppHandle, _is_shown: bool) {}

/// Hides the popover when it loses focus, and the Dock icon when the last normal window closes.
pub fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label();
    if label == TRAY {
        if let WindowEvent::Focused(false) = event {
            hide_tray(app);
        } else if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            hide_tray(app);
        }
    } else if let WindowEvent::Destroyed = event {
        let is_other_open = [SETTINGS, INSPECTOR, MAIN]
            .into_iter()
            .filter(|other| *other != label)
            .any(|other| app.get_webview_window(other).is_some());
        if !is_other_open {
            set_dock_icon(app, false);
        }
    }
}
