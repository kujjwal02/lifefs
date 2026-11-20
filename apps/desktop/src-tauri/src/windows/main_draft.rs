//! Whether the main window holds an unsaved draft, so closing it or quitting asks first. The page
//! reports each change; Rust holds the answer because only Rust sees `CloseRequested` and
//! `ExitRequested`.

use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};

use super::MAIN;

const DRAFT_LOST: &str = "Your unsaved draft will be lost.";
const CLOSE_TITLE: &str = "Close the window with an unsaved draft?";
const QUIT_TITLE: &str = "Quit lifefs with an unsaved draft?";
const DISCARD: &str = "Discard draft";
const KEEP_EDITING: &str = "Keep editing";

/// What the page says about its draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    Clear,
    Unsaved,
}

/// The draft as Rust holds it. `Asking` while the prompt is open, so a second close or quit does
/// not stack a second prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Held {
    #[default]
    Clear,
    Unsaved,
    Asking,
}

#[derive(Debug, Default)]
pub struct MainDraft(Mutex<Held>);

impl MainDraft {
    fn update<T>(&self, change: impl FnOnce(&mut Held) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The page reports its draft after each change, and `Clear` once it saves or drops it. A report
/// while the prompt is open waits for the user's answer.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `State` by value"
)]
pub fn set_main_window_draft(held: State<'_, MainDraft>, draft: DraftState) {
    held.update(|now| match (*now, draft) {
        (Held::Asking, DraftState::Clear | DraftState::Unsaved) => {}
        (Held::Clear | Held::Unsaved, DraftState::Clear) => *now = Held::Clear,
        (Held::Clear | Held::Unsaved, DraftState::Unsaved) => *now = Held::Unsaved,
    });
}

/// Forgets the draft of a window that is gone: a new window starts clear.
pub(super) fn forget(app: &AppHandle) {
    if let Some(held) = app.try_state::<MainDraft>() {
        held.update(|now| *now = Held::Clear);
    }
}

/// What the user is leaving by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    CloseWindow,
    Quit { code: i32 },
}

/// Whether the close or quit goes on now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveAnswer {
    GoOn,
    /// Held while the user chooses. Discard clears the draft and leaves again.
    Asking,
}

/// With an unsaved draft, asks before `leave` goes on.
pub fn on_leave(app: &AppHandle, leave: Leave) -> LeaveAnswer {
    let Some(held) = app.try_state::<MainDraft>() else {
        return LeaveAnswer::GoOn;
    };
    let was = held.update(|now| {
        let was = *now;
        if was == Held::Unsaved {
            *now = Held::Asking;
        }
        was
    });
    match was {
        Held::Clear => LeaveAnswer::GoOn,
        Held::Asking => LeaveAnswer::Asking,
        Held::Unsaved => {
            ask(app, leave);
            LeaveAnswer::Asking
        }
    }
}

fn ask(app: &AppHandle, leave: Leave) {
    let title = match leave {
        Leave::CloseWindow => CLOSE_TITLE,
        Leave::Quit { .. } => QUIT_TITLE,
    };
    let mut dialog = app
        .dialog()
        .message(DRAFT_LOST)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            DISCARD.to_owned(),
            KEEP_EDITING.to_owned(),
        ));
    if let Some(window) = app.get_webview_window(MAIN) {
        dialog = dialog.parent(&window);
    }
    let app = app.clone();
    dialog.show(move |is_discarded| answer(&app, leave, is_discarded));
}

fn answer(app: &AppHandle, leave: Leave, is_discarded: bool) {
    let Some(held) = app.try_state::<MainDraft>() else {
        return;
    };
    if !is_discarded {
        held.update(|now| *now = Held::Unsaved);
        return;
    }
    held.update(|now| *now = Held::Clear);
    match leave {
        Leave::Quit { code } => app.exit(code),
        Leave::CloseWindow => {
            if let Some(window) = app.get_webview_window(MAIN)
                && let Err(error) = window.close()
            {
                crate::log::warn(
                    "window.close_failed",
                    &format!("could not close the main window after Discard: {error}"),
                );
            }
        }
    }
}
