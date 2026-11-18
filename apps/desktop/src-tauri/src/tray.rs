//! The menu bar icon. A click opens the popover, an Option-click the inspector, and a right-click
//! the menu: Pause all sources, Settings…, Inspector, an update when one is ready, and Quit.

use std::sync::{Mutex, PoisonError};

use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager as _, Wry};

use crate::DesktopState;
use crate::server::SourceConnection;
use crate::updater;
use crate::windows::{self, SettingsPane};

const TRAY_ID: &str = "lifefs";
const IDLE_ICON: &[u8] = include_bytes!("../icons/tray-idle.png");
const LIVE_ICON: &[u8] = include_bytes!("../icons/tray-live.png");

/// What the pause item does when picked. It follows the sources' stored state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PauseAction {
    PauseAll,
    ResumeAll,
}

/// The menu items whose text changes, and the icon.
pub struct TrayMenu {
    icon: TrayIcon<Wry>,
    pause: MenuItem<Wry>,
    install_update: MenuItem<Wry>,
    pause_action: Mutex<PauseAction>,
}

mod item {
    pub const PAUSE: &str = "pause";
    pub const SETTINGS: &str = "settings";
    pub const INSPECTOR: &str = "inspector";
    pub const INSTALL_UPDATE: &str = "install-update";
    pub const QUIT: &str = "quit";
}

/// Builds the icon and its menu, and keeps their handles in app state.
///
/// # Errors
///
/// When macOS refuses the status item or the icon bytes do not decode.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let pause = MenuItem::with_id(app, item::PAUSE, "Pause all sources", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, item::SETTINGS, "Settings…", true, Some("Cmd+,"))?;
    let inspector = MenuItem::with_id(app, item::INSPECTOR, "Inspector", true, Some("Alt+Cmd+I"))?;
    let install_update = MenuItem::with_id(
        app,
        item::INSTALL_UPDATE,
        "Install update",
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, item::QUIT, "Quit lifefs", true, Some("Cmd+Q"))?;
    let menu = Menu::with_items(
        app,
        &[
            &pause,
            &PredefinedMenuItem::separator(app)?,
            &settings,
            &inspector,
            &PredefinedMenuItem::separator(app)?,
            &install_update,
            &quit,
        ],
    )?;
    let icon = TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(IDLE_ICON)?)
        .icon_as_template(true)
        .tooltip("lifefs")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|icon, event| on_icon_event(icon.app_handle(), &event))
        .on_menu_event(on_menu_event)
        .build(app)?;
    app.manage(TrayMenu {
        icon,
        pause,
        install_update,
        pause_action: Mutex::new(PauseAction::PauseAll),
    });
    Ok(())
}

fn on_icon_event(app: &AppHandle, event: &TrayIconEvent) {
    tauri_plugin_positioner::on_tray_event(app, event);
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        if is_option_held() {
            windows::open_inspector(app);
        } else {
            windows::toggle_tray(app);
        }
    }
}

#[cfg(target_os = "macos")]
fn is_option_held() -> bool {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags};
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option)
}

#[cfg(not(target_os = "macos"))]
fn is_option_held() -> bool {
    false
}

#[allow(clippy::needless_pass_by_value)] // Tauri's menu callback hands the event by value.
fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        item::PAUSE => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { toggle_pause(&app).await });
        }
        item::SETTINGS => windows::open_settings(app, SettingsPane::General),
        item::INSPECTOR => windows::open_inspector(app),
        item::INSTALL_UPDATE => updater::install_from_menu(app),
        item::QUIT => app.exit(0),
        _ => {}
    }
}

async fn toggle_pause(app: &AppHandle) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let action = *menu
        .pause_action
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let is_paused = action == PauseAction::PauseAll;
    let server = app.state::<DesktopState>().server();
    match server.sources_health().await {
        Ok(sources) => {
            for source in sources
                .iter()
                .filter(|source| (source.connection == SourceConnection::Paused) != is_paused)
            {
                if let Err(error) = server.set_source_paused(source.source, is_paused).await {
                    crate::log::warn(error.kind(), "could not pause or resume a source");
                }
            }
            show_pause_label(app, is_paused);
        }
        Err(error) => crate::log::warn(error.kind(), "could not read sources to pause them"),
    }
}

/// Sets the pause item from the sources' stored state.
pub fn show_pause_label(app: &AppHandle, is_all_paused: bool) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let (action, text) = if is_all_paused {
        (PauseAction::ResumeAll, "Resume all sources")
    } else {
        (PauseAction::PauseAll, "Pause all sources")
    };
    *menu
        .pause_action
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = action;
    if menu.pause.set_text(text).is_err() {
        crate::log::debug(
            "tray.menu_update_failed",
            "could not relabel the pause item",
        );
    }
}

/// Shows the record glyph while a call is live.
pub fn show_recording(app: &AppHandle, is_live: bool) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let bytes = if is_live { LIVE_ICON } else { IDLE_ICON };
    let changed = Image::from_bytes(bytes)
        .and_then(|icon| menu.icon.set_icon(Some(icon)))
        .and_then(|()| menu.icon.set_icon_as_template(true));
    if changed.is_err() {
        tracing::debug!(
            error.kind = "tray.icon_update_failed",
            "could not change the menu bar icon"
        );
    }
}

/// Offers the downloaded version in the menu, or hides the item when none is ready.
pub fn show_update(app: &AppHandle, ready_version: Option<&str>) {
    let Some(menu) = app.try_state::<TrayMenu>() else {
        return;
    };
    let text = ready_version.map_or_else(
        || "Install update".to_owned(),
        |version| format!("Install update {version} and restart"),
    );
    let changed = menu
        .install_update
        .set_text(text)
        .and_then(|()| menu.install_update.set_enabled(ready_version.is_some()));
    if changed.is_err() {
        tracing::debug!(
            error.kind = "tray.menu_update_failed",
            "could not change the update item"
        );
    }
}
