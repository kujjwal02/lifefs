//! The speech route the Settings pane shows for a call language. The rule is
//! `lifefs_desktop_jobs::next_call_route`, the one the job host pins a call's route with, so
//! the pane cannot promise a route the host does not take.

use lifefs_desktop_jobs::{NextCallRoute, SpeechRoute, next_call_route};
use lifefs_settings::CallLanguage;
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;

/// Where the next call in a language is heard, with the models installed now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CallRoute {
    /// On this Mac. Deepgram hears only a stretch the Mac found speech in and no words.
    OnMac,
    /// On this Mac. Deepgram does not take the language.
    OnMacOnly,
    /// Deepgram hears every stretch of speech. Silence is not sent.
    Deepgram,
    /// No speech model is installed; every call waits for it.
    NeedsSpeechModel,
    /// No installed model covers the language and Deepgram does not take it.
    NeedsMultilingualModel,
    /// The models folder did not read, so the route is unknown and the next call fails.
    ModelsUnreadable,
}

/// The route of the next call in `language`. The models folder is read on a blocking thread,
/// off the main thread.
///
/// # Errors
///
/// A `CommandError` when the folder read stops on a panic.
#[tauri::command]
#[specta::specta]
pub async fn call_language_route(
    app: AppHandle,
    language: CallLanguage,
) -> Result<CallRoute, CommandError> {
    let models_dir = app.state::<DesktopState>().dirs().models();
    let next = tauri::async_runtime::spawn_blocking(move || next_call_route(language, &models_dir))
        .await
        .map_err(|_| {
            crate::log::error(
                "settings.models_read_panicked",
                "the models folder read panicked",
            );
            CommandError::new("The models folder read stopped on an internal error.")
        })?;
    Ok(match next {
        NextCallRoute::Route(SpeechRoute::OnMac) => CallRoute::OnMac,
        NextCallRoute::Route(SpeechRoute::OnMacOnly) => CallRoute::OnMacOnly,
        NextCallRoute::Route(SpeechRoute::Deepgram) => CallRoute::Deepgram,
        NextCallRoute::NeedsSpeechModel => CallRoute::NeedsSpeechModel,
        NextCallRoute::NeedsMultilingualModel => CallRoute::NeedsMultilingualModel,
        NextCallRoute::ModelsUnreadable => CallRoute::ModelsUnreadable,
    })
}
