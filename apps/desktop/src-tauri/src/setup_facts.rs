//! The facts of this Mac that the Setup checklist needs and the server cannot know: the macOS
//! permission answers, the speech model on disk and the extension's status. Setup derives every
//! step from live state, so nothing here stores an "onboarding done" mark. At each launch the
//! app opens Settings on Setup while a step a call needs is not done.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `AppHandle` by value"
)]

pub mod extension_status;
pub mod server_facts;

use lifefs_permissions::PermissionState;
use serde::Serialize;
use tauri::AppHandle;

use self::extension_status::ExtensionStatus;
use crate::commands::CommandError;
use crate::local_models::{self, ModelSet, ModelSetInstall};
use crate::log;
use crate::permission_rows::{self, PermissionKind, PermissionRow};
use crate::windows::{self, SettingsPane};

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SetupFacts {
    pub microphone: PermissionState,
    /// `unknown` when macOS's record cannot be read and no capture has met a refusal yet.
    pub system_audio: PermissionState,
    pub accessibility: PermissionState,
    pub speech_model: ModelSetInstall,
    pub extension: ExtensionStatus,
}

/// The reads a call needs, shared by the Setup command and the launch check so a failure
/// reads the same in both.
async fn read_call_facts(
    app: &AppHandle,
) -> Result<(Vec<PermissionRow>, ModelSetInstall), CommandError> {
    let rows = permission_rows::read_rows(app).await?;
    let speech_model = local_models::local_models(app.clone(), ModelSet::Speech)
        .await?
        .install;
    Ok((rows, speech_model))
}

async fn read_facts(app: &AppHandle) -> Result<SetupFacts, CommandError> {
    let (rows, speech_model) = read_call_facts(app).await?;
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
/// A `CommandError` when the permission reader failed, the model catalogue in this build is
/// invalid or the outbox did not open. The window shows the failure; it is never a done step.
#[tauri::command]
#[specta::specta]
pub async fn setup_facts(app: AppHandle) -> Result<SetupFacts, CommandError> {
    read_facts(&app).await
}

/// Whether a permission answer lets a call be heard. System audio `unknown` counts as done:
/// macOS often cannot report that permission until a capture meets a refusal, and a Setup window
/// at every launch for a fact nobody can read would teach the user to close it. The microphone
/// is always readable, so its `unknown` is not done.
const fn is_answered(permission: PermissionKind, answer: PermissionState) -> bool {
    match answer {
        PermissionState::Granted => true,
        PermissionState::Unknown => match permission {
            PermissionKind::SystemAudio => true,
            PermissionKind::Microphone
            | PermissionKind::ScreenRecording
            | PermissionKind::Accessibility
            | PermissionKind::InputMonitoring
            | PermissionKind::Calendar
            | PermissionKind::Notifications => false,
        },
        PermissionState::Denied | PermissionState::NotDetermined => false,
    }
}

fn is_ready_for_calls(
    microphone: PermissionState,
    system_audio: PermissionState,
    speech_model: &ModelSetInstall,
) -> bool {
    let is_model_ready = match speech_model {
        ModelSetInstall::Installed => true,
        ModelSetInstall::NotInstalled
        | ModelSetInstall::Installing { .. }
        | ModelSetInstall::Failed { .. } => false,
    };
    is_answered(PermissionKind::Microphone, microphone)
        && is_answered(PermissionKind::SystemAudio, system_audio)
        && is_model_ready
}

/// Opens Settings on Setup when the microphone, system audio or the speech model is not ready.
/// Runs once at launch, after the permission reader started.
pub fn open_when_not_ready(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok((rows, speech_model)) = read_call_facts(&app).await else {
            // An unreadable fact is the case Setup exists for, so it opens, and the log says why.
            log::error(
                "setup.call_facts_unreadable",
                "the launch check could not read the call permissions or the speech model",
            );
            windows::open_settings(&app, SettingsPane::Setup);
            return;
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
