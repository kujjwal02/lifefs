//! The menu bar item (decision 71). A left or right click opens a native menu built from one
//! `TrayState`; an Option-click opens the inspector. An accessibility press opens the menu, so
//! `VoiceOver` and Switch Control reach every item.

mod icon;
pub mod model;
mod native;
mod notes_folder;

pub use self::notes_folder::open as open_notes_folder;

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::MenuEvent;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager as _};

use self::icon::{CallIndicator, IDLE_ICON, MenuBarPicture};
use self::model::{CallNow, Feed, MenuEntry, TrayAction, TrayState};
use crate::windows;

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
    /// `None` when macOS gave the status item no button: then no press reaches it either.
    #[cfg(target_os = "macos")]
    _accessibility_press: Option<lifefs_desktop_macos::StatusItemPress>,
}

/// Builds the icon and its menu, and keeps their handles in app state.
///
/// # Errors
///
/// When macOS refuses the status item or the icon bytes do not decode.
pub fn install(app: &AppHandle, on_action: OnAction) -> tauri::Result<()> {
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
        .on_menu_event(move |app, event| on_menu_event(app, &event, on_action))
        .build(app)?;
    app.manage(TrayMenu {
        #[cfg(target_os = "macos")]
        _accessibility_press: answer_accessibility_press(app, &icon)?,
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
        on_press(app);
    }
}

fn on_press(app: &AppHandle) {
    if is_option_held() {
        windows::open_inspector(app, None);
    } else {
        open_menu(app);
    }
}

/// Opens the menu when an accessibility client presses the status item, as a click does.
#[cfg(target_os = "macos")]
fn answer_accessibility_press(
    app: &AppHandle,
    icon: &tauri::tray::TrayIcon<tauri::Wry>,
) -> tauri::Result<Option<lifefs_desktop_macos::StatusItemPress>> {
    let app = app.clone();
    icon.with_inner_tray_icon(move |inner| {
        let status_item = inner.ns_status_item()?;
        lifefs_desktop_macos::StatusItemPress::start(&status_item, move || {
            // The client's press waits for this action to return, and the menu tracks the
            // pointer until it closes, so the menu opens on the next turn of the event loop.
            let pressed_app = app.clone();
            if app
                .run_on_main_thread(move || on_press(&pressed_app))
                .is_err()
            {
                crate::log::debug("tray.menu_open_failed", "could not open the menu");
            }
        })
    })
}

#[cfg(target_os = "macos")]
fn is_option_held() -> bool {
    lifefs_desktop_macos::is_option_held()
}

#[cfg(not(target_os = "macos"))]
fn is_option_held() -> bool {
    false
}

/// Runs a clicked item's action. The app passes it in, so the menu does not depend on the
/// modules its items drive.
pub type OnAction = fn(&AppHandle, TrayAction);

fn on_menu_event(app: &AppHandle, event: &MenuEvent, on_action: OnAction) {
    let action = app.try_state::<TrayMenu>().and_then(|menu| {
        let shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.actions.get(event.id().as_ref()).cloned()
    });
    if let Some(action) = action {
        on_action(app, action);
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
