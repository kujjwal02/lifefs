//! The menu bar item (decision 71). A left or right click opens a native menu built from one
//! `TrayState`; an Option-click opens the inspector. An accessibility press opens the menu, so
//! `VoiceOver` and Switch Control reach every item.

mod icon;
pub mod menu_reads;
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
use self::model::{MenuEntry, TrayAction, TrayState};
use self::native::BuiltItem;
use crate::server_pace::CallPresence;
use crate::windows;

const TRAY_ID: &str = "lifefs";

/// What the menu and the tooltip show now, the items of the menu built from it, and the action
/// behind each of its items.
struct Shown {
    state: TrayState,
    entries: Vec<MenuEntry>,
    items: Vec<BuiltItem>,
    actions: HashMap<String, TrayAction>,
    tooltip: String,
}

/// When `update` redraws the menu's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    /// Only when the model changed. The live call rows change a few times a minute during a
    /// call; the other reads mostly change nothing.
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
    let tooltip = model::tooltip(&state);
    let built = native::build(app, &entries)?;
    let icon = TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(IDLE_ICON)?)
        .icon_as_template(true)
        .tooltip(&tooltip)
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
            items: built.items,
            actions: built.actions,
            tooltip,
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

/// Whether a call is under way, for the pace of the server reads. `NoCall` before the menu is
/// installed.
pub fn call_presence(app: &AppHandle) -> CallPresence {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return CallPresence::NoCall;
    };
    let shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
    shown.state.call_presence()
}

/// Whether a call row waits on the detector feed, so the second-by-second watch has a row to
/// redraw. `false` before the menu is installed.
pub fn is_watching_calls(app: &AppHandle) -> bool {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return false;
    };
    let shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
    shown.state.is_watching_calls()
}

/// The rows `update` draws: the model's new rows, and the rows and items shown now.
struct RowsDue {
    entries: Vec<MenuEntry>,
    shown_entries: Vec<MenuEntry>,
    shown_items: Vec<BuiltItem>,
}

/// Changes the menu's state, then redraws the icon, the tooltip and the menu's rows as `rebuild`
/// says. Rows that keep their places change their text in place, so an open menu stays open; a
/// change of rows builds a new menu.
///
/// Building or changing items waits for the main thread, and the main thread locks `shown` to
/// route a click, so `shown` is never held while items are built or changed. `rebuilding` keeps
/// two redraws in order. Never call this on the main thread: a redraw there would wait for itself.
pub fn update(app: &AppHandle, rebuild: Rebuild, change: impl FnOnce(&mut TrayState)) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let _rebuilding = menu
        .rebuilding
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (call, tooltip, rows) = {
        let mut shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut shown.state);
        let entries = model::menu(&shown.state);
        let is_changed = entries != shown.entries;
        let tooltip = model::tooltip(&shown.state);
        let tooltip = (tooltip != shown.tooltip).then(|| {
            shown.tooltip.clone_from(&tooltip);
            tooltip
        });
        let rows = match rebuild {
            Rebuild::WhenChanged if !is_changed => None,
            Rebuild::WhenChanged | Rebuild::Always => Some(RowsDue {
                entries,
                shown_entries: shown.entries.clone(),
                shown_items: shown.items.clone(),
            }),
        };
        (CallIndicator::of(&shown.state), tooltip, rows)
    };
    if let Some(call) = call {
        menu.picture.show_call(call);
    }
    if let Some(tooltip) = tooltip
        && menu.picture.icon.set_tooltip(Some(tooltip)).is_err()
    {
        crate::log::debug("tray.tooltip_update_failed", "could not change the tooltip");
    }
    let Some(rows) = rows else {
        return;
    };
    if native::is_same_shape(&rows.shown_entries, &rows.entries) {
        match native::retext(
            &rows.shown_items,
            &rows.shown_entries,
            &rows.entries,
            rebuild,
        ) {
            Ok(()) => {
                let mut shown = menu.shown.lock().unwrap_or_else(PoisonError::into_inner);
                shown.actions = native::actions_of(&rows.entries);
                shown.entries = rows.entries;
                return;
            }
            // Items changed so far show the new text; a new menu replaces them all.
            Err(error) => crate::log::warn(
                "tray.menu_update_failed",
                &format!("could not change the menu's rows in place, so it is rebuilt: {error}"),
            ),
        }
    }
    rebuild_menu(app, &menu, rows.entries);
}

/// Builds a new menu for `entries` and shows it in place of the old one.
fn rebuild_menu(app: &AppHandle, menu: &TrayMenu, entries: Vec<MenuEntry>) {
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
    shown.items = built.items;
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
    // The permission rows are read on a slow timer; the owner who opens the menu after a change
    // in System Settings sees the new answer while the menu is open.
    menu_reads::read_permissions_soon(app);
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

/// Shows the updater's phase in the menu's update row.
pub fn show_update(app: &AppHandle, offer: model::UpdateOffer) {
    update(app, Rebuild::WhenChanged, |state| state.update = offer);
}
