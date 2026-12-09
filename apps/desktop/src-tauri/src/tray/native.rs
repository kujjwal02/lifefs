//! Turns the menu model into Tauri menu items, which Tauri draws as an `NSMenu` on macOS. A model
//! with the same rows as the shown one changes the shown items' text in place, so an open menu
//! stays open while its rows change.

use std::collections::HashMap;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Wry};

use super::Rebuild;
use super::model::{MenuEntry, TrayAction};

/// The built menu, a handle on each of its items, and the action behind each clickable item id.
pub struct BuiltMenu {
    pub menu: Menu<Wry>,
    pub items: Vec<BuiltItem>,
    pub actions: HashMap<String, TrayAction>,
}

/// A built row, in the order of the entries it was built from.
#[derive(Clone)]
pub enum BuiltItem {
    /// A status row or an action row.
    Text(MenuItem<Wry>),
    Separator,
    Check(CheckMenuItem<Wry>),
    Submenu {
        submenu: Submenu<Wry>,
        items: Vec<BuiltItem>,
    },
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
    let items = append_all(app, &Parent::Menu(&menu), entries)?;
    Ok(BuiltMenu {
        menu,
        items,
        actions: actions_of(entries),
    })
}

fn append_all(
    app: &AppHandle,
    parent: &Parent<'_>,
    entries: &[MenuEntry],
) -> tauri::Result<Vec<BuiltItem>> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = match entry {
            MenuEntry::Status(text) => {
                let item = MenuItem::new(app, literal(text), false, None::<&str>)?;
                parent.append(&item)?;
                BuiltItem::Text(item)
            }
            MenuEntry::Separator => {
                parent.append(&PredefinedMenuItem::separator(app)?)?;
                BuiltItem::Separator
            }
            MenuEntry::Action {
                text,
                action,
                accelerator,
            } => {
                let item =
                    MenuItem::with_id(app, action.menu_id(), literal(text), true, *accelerator)?;
                parent.append(&item)?;
                BuiltItem::Text(item)
            }
            MenuEntry::Check {
                text,
                is_checked,
                action,
            } => {
                let item = CheckMenuItem::with_id(
                    app,
                    action.menu_id(),
                    literal(text),
                    true,
                    *is_checked,
                    None::<&str>,
                )?;
                parent.append(&item)?;
                BuiltItem::Check(item)
            }
            MenuEntry::Submenu { text, entries } => {
                let submenu = Submenu::new(app, literal(text), true)?;
                let items = append_all(app, &Parent::Submenu(&submenu), entries)?;
                parent.append(&submenu)?;
                BuiltItem::Submenu { submenu, items }
            }
        };
        items.push(item);
    }
    Ok(items)
}

/// The action behind each clickable item id of `entries`, submenus included.
pub fn actions_of(entries: &[MenuEntry]) -> HashMap<String, TrayAction> {
    let mut actions = HashMap::new();
    collect_actions(entries, &mut actions);
    actions
}

fn collect_actions(entries: &[MenuEntry], actions: &mut HashMap<String, TrayAction>) {
    for entry in entries {
        match entry {
            MenuEntry::Status(_) | MenuEntry::Separator => {}
            MenuEntry::Action { action, .. } | MenuEntry::Check { action, .. } => {
                actions.insert(action.menu_id(), action.clone());
            }
            MenuEntry::Submenu { entries, .. } => collect_actions(entries, actions),
        }
    }
}

/// Whether `next` has the rows of `shown` in the same places, each with the same kind, item id
/// and shortcut, so the shown items can take `next`'s text and marks in place.
pub fn is_same_shape(shown: &[MenuEntry], next: &[MenuEntry]) -> bool {
    shown.len() == next.len()
        && shown
            .iter()
            .zip(next)
            .all(|(shown, next)| is_same_row(shown, next))
}

fn is_same_row(shown: &MenuEntry, next: &MenuEntry) -> bool {
    match shown {
        MenuEntry::Status(_) => matches!(next, MenuEntry::Status(_)),
        MenuEntry::Separator => matches!(next, MenuEntry::Separator),
        MenuEntry::Action {
            action,
            accelerator,
            ..
        } => matches!(
            next,
            MenuEntry::Action { action: next_action, accelerator: next_accelerator, .. }
                if next_action.menu_id() == action.menu_id() && next_accelerator == accelerator
        ),
        MenuEntry::Check { action, .. } => matches!(
            next,
            MenuEntry::Check { action: next_action, .. }
                if next_action.menu_id() == action.menu_id()
        ),
        MenuEntry::Submenu { entries, .. } => matches!(
            next,
            MenuEntry::Submenu { entries: next_entries, .. }
                if is_same_shape(entries, next_entries)
        ),
    }
}

/// Gives the items built from `shown` the text and marks of `next`, which `is_same_shape` says
/// has the same rows. Only a changed row is set, except that `Rebuild::Always` sets every mark:
/// a click flips a check item's mark by itself.
///
/// # Errors
///
/// When the main thread does not answer to change an item.
pub fn retext(
    items: &[BuiltItem],
    shown: &[MenuEntry],
    next: &[MenuEntry],
    rebuild: Rebuild,
) -> tauri::Result<()> {
    for ((item, shown_entry), next_entry) in items.iter().zip(shown).zip(next) {
        let is_text_changed = |text: &String| text_of(shown_entry) != Some(text);
        match (item, next_entry) {
            (BuiltItem::Text(item), MenuEntry::Status(text) | MenuEntry::Action { text, .. }) => {
                if is_text_changed(text) {
                    item.set_text(literal(text))?;
                }
            }
            (
                BuiltItem::Check(item),
                MenuEntry::Check {
                    text, is_checked, ..
                },
            ) => {
                if is_text_changed(text) {
                    item.set_text(literal(text))?;
                }
                let was_checked = matches!(
                    shown_entry,
                    MenuEntry::Check {
                        is_checked: true,
                        ..
                    }
                );
                let is_mark_due = match rebuild {
                    Rebuild::Always => true,
                    Rebuild::WhenChanged => was_checked != *is_checked,
                };
                if is_mark_due {
                    item.set_checked(*is_checked)?;
                }
            }
            (BuiltItem::Submenu { submenu, items }, MenuEntry::Submenu { text, entries }) => {
                if is_text_changed(text) {
                    submenu.set_text(literal(text))?;
                }
                let shown_entries: &[MenuEntry] = match shown_entry {
                    MenuEntry::Submenu { entries, .. } => entries,
                    MenuEntry::Status(_)
                    | MenuEntry::Separator
                    | MenuEntry::Action { .. }
                    | MenuEntry::Check { .. } => &[],
                };
                retext(items, shown_entries, entries, rebuild)?;
            }
            // A separator has nothing to change, and `is_same_shape` rules out a kind change.
            (
                BuiltItem::Text(_)
                | BuiltItem::Separator
                | BuiltItem::Check(_)
                | BuiltItem::Submenu { .. },
                MenuEntry::Status(_)
                | MenuEntry::Separator
                | MenuEntry::Action { .. }
                | MenuEntry::Check { .. }
                | MenuEntry::Submenu { .. },
            ) => {}
        }
    }
    Ok(())
}

fn text_of(entry: &MenuEntry) -> Option<&String> {
    match entry {
        MenuEntry::Status(text)
        | MenuEntry::Action { text, .. }
        | MenuEntry::Check { text, .. }
        | MenuEntry::Submenu { text, .. } => Some(text),
        MenuEntry::Separator => None,
    }
}

/// The menu library reads `&` as a mnemonic marker and drops it, so a title like "R&D sync" keeps
/// its `&` only when doubled.
fn literal(text: &str) -> String {
    text.replace('&', "&&")
}
