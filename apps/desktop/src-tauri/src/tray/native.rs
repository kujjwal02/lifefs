//! Turns the menu model into Tauri menu items, which Tauri draws as an `NSMenu` on macOS.

use std::collections::HashMap;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Wry};

use super::model::{MenuEntry, TrayAction};

/// The built menu and the action behind each clickable item id.
pub struct BuiltMenu {
    pub menu: Menu<Wry>,
    pub actions: HashMap<String, TrayAction>,
}

/// Where a built item goes: the top menu or a submenu. Both take items the same way.
enum Parent<'a> {
    Menu(&'a Menu<Wry>),
    Submenu(&'a Submenu<Wry>),
}

impl Parent<'_> {
    fn append(&self, item: &dyn tauri::menu::IsMenuItem<Wry>) -> tauri::Result<()> {
        match self {
            Self::Menu(menu) => menu.append(item),
            Self::Submenu(submenu) => submenu.append(item),
        }
    }
}

/// Builds the menu for `entries`.
///
/// # Errors
///
/// When the main thread does not answer to create an item.
pub fn build(app: &AppHandle, entries: &[MenuEntry]) -> tauri::Result<BuiltMenu> {
    let menu = Menu::new(app)?;
    let mut actions = HashMap::new();
    append_all(app, &Parent::Menu(&menu), entries, &mut actions)?;
    Ok(BuiltMenu { menu, actions })
}

fn append_all(
    app: &AppHandle,
    parent: &Parent<'_>,
    entries: &[MenuEntry],
    actions: &mut HashMap<String, TrayAction>,
) -> tauri::Result<()> {
    for entry in entries {
        match entry {
            MenuEntry::Status(text) => {
                parent.append(&MenuItem::new(app, literal(text), false, None::<&str>)?)?;
            }
            MenuEntry::Separator => parent.append(&PredefinedMenuItem::separator(app)?)?,
            MenuEntry::Action {
                text,
                action,
                accelerator,
            } => {
                let id = action.menu_id();
                parent.append(&MenuItem::with_id(
                    app,
                    &id,
                    literal(text),
                    true,
                    *accelerator,
                )?)?;
                actions.insert(id, action.clone());
            }
            MenuEntry::Check {
                text,
                is_checked,
                action,
            } => {
                let id = action.menu_id();
                parent.append(&CheckMenuItem::with_id(
                    app,
                    &id,
                    literal(text),
                    true,
                    *is_checked,
                    None::<&str>,
                )?)?;
                actions.insert(id, action.clone());
            }
            MenuEntry::Submenu { text, entries } => {
                let submenu = Submenu::new(app, literal(text), true)?;
                append_all(app, &Parent::Submenu(&submenu), entries, actions)?;
                parent.append(&submenu)?;
            }
        }
    }
    Ok(())
}

/// The menu library reads `&` as a mnemonic marker and drops it, so a title like "R&D sync" keeps
/// its `&` only when doubled.
fn literal(text: &str) -> String {
    text.replace('&', "&&")
}
