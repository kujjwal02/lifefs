//! The menu bar item (decision 71). A left or right click opens a native menu built from one
//! `TrayState`; an Option-click opens the inspector.

mod icon;
pub mod model;
mod native;
mod notes_folder;

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::MenuEvent;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager as _};

use self::icon::{CallIndicator, IDLE_ICON, MenuBarPicture};
use self::model::{CallNow, Feed, MenuEntry, TrayAction, TrayState};
use crate::windows::{self, MainTarget, SettingsPane};
use crate::{call_stop, pause_menu, server_watch, updater, uploads};

const TRAY_ID: &str = "lifefs";

/// What the menu shows now, and the action behind each item of the menu built from it.
struct Shown {
    state: TrayState,
    entries: Vec<MenuEntry>,
    actions: HashMap<String, TrayAction>,
}

/// When `update` rebuilds the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    /// Only when the model changed. The 10 s poll mostly changes nothing.
    WhenChanged,
    /// Always. A click flips a check item's mark by itself, so after a source switch the menu
    /// is drawn again from the model even when the model did not change.
    Always,
}

pub struct TrayMenu {
    picture: MenuBarPicture,
    shown: Mutex<Shown>,
    rebuilding: Mutex<()>,
}

/// Builds the icon and its menu, and keeps their handles in app state.
///
/// # Errors
///
/// When macOS refuses the status item or the icon bytes do not decode.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let state = TrayState::default();
    let entries = model::menu(&state);
    let built = native::build(app, &entries)?;
    let icon = TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(IDLE_ICON)?)
        .icon_as_template(true)
        .tooltip("lifefs")
        .menu(&built.menu)
        // A left click opens the menu from `on_icon_event`, so an Option-click can open the
        // inspector instead.
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|icon, event| on_icon_event(icon.app_handle(), &event))
        .on_menu_event(on_menu_event)
        .build(app)?;
    app.manage(TrayMenu {
        picture: MenuBarPicture::new(app, icon)?,
        shown: Mutex::new(Shown {
            state,
            entries,
            actions: built.actions,
        }),
        rebuilding: Mutex::new(()),
    });
    Ok(())
}

/// The menu's state now.
pub fn state(app: &AppHandle) -> Option<TrayState> {
    let menu = app.try_state::<TrayMenu>()?;
    let shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
    Some(shown.state.clone())
}

/// Changes the menu's state, then redraws the icon and rebuilds the menu as `rebuild` says.
///
/// Building items waits for the main thread, and the main thread locks `shown` to route a click,
/// so `shown` is never held while items are built. `rebuilding` keeps two rebuilds in order.
/// Never call this on the main thread: a rebuild there would wait for itself.
pub fn update(app: &AppHandle, rebuild: Rebuild, change: impl FnOnce(&mut TrayState)) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let _rebuilding = menu
        .rebuilding
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (call, entries) = {
        let mut shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut shown.state);
        let entries = model::menu(&shown.state);
        let is_changed = entries != shown.entries;
        // A failed read keeps the dot as it was: a server that goes down mid-call does not stop
        // Meet capturing into the outbox.
        let call = match &shown.state.call {
            Feed::Read(CallNow::Live { .. }) => Some(CallIndicator::Live),
            Feed::Loading | Feed::Read(CallNow::Idle) => Some(CallIndicator::Idle),
            Feed::Failed(_) => None,
        };
        match rebuild {
            Rebuild::WhenChanged if !is_changed => (call, None),
            Rebuild::WhenChanged | Rebuild::Always => (call, Some(entries)),
        }
    };
    if let Some(call) = call {
        menu.picture.show_call(call);
    }
    let Some(entries) = entries else {
        return;
    };
    let built = match native::build(app, &entries) {
        Ok(built) => built,
        Err(error) => {
            crate::log::warn(
                "tray.menu_update_failed",
                &format!("could not build the menu, so it keeps its old rows: {error}"),
            );
            return;
        }
    };
    // The new ids join the map before the new menu shows, so a click on it always finds its
    // action; ids name actions, so the old menu's clicks still resolve meanwhile.
    menu.shown
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .actions
        .extend(built.actions.clone());
    if let Err(error) = menu.picture.icon.set_menu(Some(built.menu)) {
        crate::log::warn(
            "tray.menu_update_failed",
            &format!("could not show the rebuilt menu, so it keeps its old rows: {error}"),
        );
        return;
    }
    let mut shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
    shown.entries = entries;
    shown.actions = built.actions;
}

/// Opens the menu under the icon, as a click on it does.
#[expect(
    clippy::redundant_closure_for_method_calls,
    reason = "the inner icon type is tray-icon's, which Tauri does not re-export to name"
)]
pub fn open_menu(app: &AppHandle) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    if menu
        .picture
        .icon
        .with_inner_tray_icon(|inner| inner.show_menu())
        .is_err()
    {
        crate::log::debug("tray.menu_open_failed", "could not open the menu");
    }
}

fn on_icon_event(app: &AppHandle, event: &TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        if is_option_held() {
            windows::open_inspector(app, None);
        } else {
            open_menu(app);
        }
    }
}

#[cfg(target_os = "macos")]
fn is_option_held() -> bool {
    lifefs_desktop_macos::is_option_held()
}

#[cfg(not(target_os = "macos"))]
fn is_option_held() -> bool {
    false
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri's menu callback hands the event by value"
)]
fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let action = app.try_state::<TrayMenu>().and_then(|menu| {
        let shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.actions.get(event.id().as_ref()).cloned()
    });
    let Some(action) = action else {
        return;
    };
    match action {
        TrayAction::StopCall(target) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                call_stop::stop(&app, &target).await;
                server_watch::refresh(&app).await;
            });
        }
        TrayAction::Reconnect => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { server_watch::reconnect(&app).await });
        }
        TrayAction::RetryUploads => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if uploads::requeue_rejected(&app).await.is_none() {
                    crate::log::warn(
                        "outbox.requeue_failed",
                        "the rejected uploads could not be queued again",
                    );
                }
                server_watch::refresh(&app).await;
            });
        }
        TrayAction::OpenMain => windows::open_main(app, MainTarget::Today),
        TrayAction::OpenMeeting(meeting_id) => windows::open_main(
            app,
            MainTarget::Meeting {
                meeting_id,
                at_ms: 0,
            },
        ),
        TrayAction::OpenNotesFolder => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { notes_folder::open(&app).await });
        }
        TrayAction::SwitchSource { source, to } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                pause_menu::switch_source(&app, source, to).await;
            });
        }
        TrayAction::OpenSourceSettings => windows::open_settings(app, SettingsPane::Sources),
        TrayAction::SwitchAll(to) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { pause_menu::switch_all(&app, to).await });
        }
        TrayAction::OpenSettings => windows::open_settings(app, SettingsPane::General),
        TrayAction::OpenInspector => windows::open_inspector(app, None),
        TrayAction::InstallUpdate => updater::install_from_menu(app),
        TrayAction::Quit => app.exit(0),
    }
}

/// Offers the downloaded version in the menu, or drops the item when none is ready.
pub fn show_update(app: &AppHandle, ready_version: Option<&str>) {
    update(app, Rebuild::WhenChanged, |state| {
        state.update = ready_version.map_or(model::UpdateOffer::NoneReady, |version| {
            model::UpdateOffer::Ready {
                version: version.to_owned(),
            }
        });
    });
}
