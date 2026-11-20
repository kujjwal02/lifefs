//! Whether the main window holds an unsaved draft, so closing it asks first. The page reports
//! each change; Rust holds the answer because only Rust sees `CloseRequested`.

use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use tauri::{AppHandle, Manager as _, State};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};

use super::MAIN;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    #[default]
    Clear,
    Unsaved,
}

#[derive(Debug, Default)]
pub struct MainDraft(Mutex<DraftState>);

impl MainDraft {
    fn now(&self) -> DraftState {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, draft: DraftState) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = draft;
    }
}

/// The page reports its draft after each change, and `Clear` once it saves or drops it.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their `State` by value.
pub fn set_main_window_draft(held: State<'_, MainDraft>, draft: DraftState) {
    held.set(draft);
}

/// What a close request does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseAnswer {
    Close,
    /// The close is held while the user chooses.
    Asking,
}

/// With an unsaved draft, asks before the window closes; Discard clears the draft and closes it
/// again, which then goes through.
pub(super) fn on_close_requested(app: &AppHandle) -> CloseAnswer {
    let Some(held) = app.try_state::<MainDraft>() else {
        return CloseAnswer::Close;
    };
    match held.now() {
        DraftState::Clear => CloseAnswer::Close,
        DraftState::Unsaved => {
            let app = app.clone();
            app.dialog()
                .message("Your unsaved draft will be lost.")
                .title("Close lifefs with an unsaved draft?")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Discard draft".to_owned(),
                    "Keep editing".to_owned(),
                ))
                .show(move |is_discarded| {
                    if !is_discarded {
                        return;
                    }
                    if let Some(held) = app.try_state::<MainDraft>() {
                        held.set(DraftState::Clear);
                    }
                    if let Some(window) = app.get_webview_window(MAIN)
                        && let Err(error) = window.close()
                    {
                        crate::log::warn(
                            "window.close_failed",
                            &format!("could not close the main window after Discard: {error}"),
                        );
                    }
                });
            CloseAnswer::Asking
        }
    }
}
