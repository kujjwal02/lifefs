//! The facts of this Mac that the Setup checklist needs and the server cannot know: the macOS
//! permission answers, the speech model on disk and the extension's status. Setup derives every
//! step from live state, so nothing here stores an "onboarding done" mark. At each launch the
//! app opens Settings on Setup while a step a call needs is not done.

// Tauri hands commands their `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

pub mod extension_status;
pub mod server_facts;

use serde::Serialize;
use tauri::AppHandle;

use self::extension_status::ExtensionStatus;
use crate::commands::CommandError;
use crate::local_models::{self, ModelSet, ModelSetInstall};
use crate::permission_rows::{self, PermissionAnswer, PermissionKind};
use crate::windows::{self, SettingsPane};

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SetupFacts {
    pub microphone: PermissionAnswer,
    /// `unknown` when macOS's record cannot be read and no capture has met a refusal yet.
    pub system_audio: PermissionAnswer,
    pub accessibility: PermissionAnswer,
    pub speech_model: ModelSetInstall,
    pub extension: ExtensionStatus,
}

async fn read_facts(app: &AppHandle) -> Result<SetupFacts, CommandError> {
    let rows = permission_rows::rows_or_none(app).await;
    let speech_model = local_models::local_models(app.clone(), ModelSet::Speech)
        .await?
        .install;
    Ok(SetupFacts {
        microphone: permission_rows::answer_in(&rows, PermissionKind::Microphone),
        system_audio: permission_rows::answer_in(&rows, PermissionKind::SystemAudio),
        accessibility: permission_rows::answer_in(&rows, PermissionKind::Accessibility),
        speech_model,
        extension: extension_status::read_status(app)?,
    })
}

/// The local facts of the Setup checklist. Never prompts.
///
/// # Errors
///
/// A `CommandError` when the model catalogue in this build is invalid or the outbox did not
/// open.
#[tauri::command]
#[specta::specta]
pub async fn setup_facts(app: AppHandle) -> Result<SetupFacts, CommandError> {
    read_facts(&app).await
}

/// Whether a call can be heard and transcribed on this Mac. `unknown` counts as done: macOS
/// gives no answer to read for system audio until a capture meets one, and a Setup window at
/// every launch for a fact nobody can read would teach the user to close it.
const fn is_answered(answer: PermissionAnswer) -> bool {
    match answer {
        PermissionAnswer::Granted | PermissionAnswer::Unknown => true,
        PermissionAnswer::Denied | PermissionAnswer::NotDetermined => false,
    }
}

fn is_ready_for_calls(
    microphone: PermissionAnswer,
    system_audio: PermissionAnswer,
    speech_model: &ModelSetInstall,
) -> bool {
    let is_model_ready = match speech_model {
        ModelSetInstall::Installed => true,
        ModelSetInstall::NotInstalled
        | ModelSetInstall::Installing { .. }
        | ModelSetInstall::Failed { .. } => false,
    };
    is_answered(microphone) && is_answered(system_audio) && is_model_ready
}

/// Opens Settings on Setup when the microphone, system audio or the speech model is not ready.
/// Runs once at launch, after the permission reader started.
pub fn open_when_not_ready(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let rows = permission_rows::rows_or_none(&app).await;
        let speech_model = match local_models::local_models(app.clone(), ModelSet::Speech).await {
            Ok(set) => set.install,
            Err(_) => ModelSetInstall::NotInstalled,
        };
        let microphone = permission_rows::answer_in(&rows, PermissionKind::Microphone);
        let system_audio = permission_rows::answer_in(&rows, PermissionKind::SystemAudio);
        if is_ready_for_calls(microphone, system_audio, &speech_model) {
            return;
        }
        tracing::info!("a required setup step is open; Settings opens on Setup");
        windows::open_settings(&app, SettingsPane::Setup);
    });
}
