//! The tray's Settings reads: the notes folder (read and change) through the settings service,
//! and whether the summary runner works.

use std::path::PathBuf;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use jiff::Timestamp;
use lifefs_agents::{ClaudeBilling, ClaudeModel, ClaudeProfile, Failure, HealthOutcome};
use lifefs_meetings::notes_folder;
use lifefs_settings::{FieldChange, NoteFileName, Settings, SettingsCommand, SettingsError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::agent_health::HealthTarget;
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotesSettingsView {
    /// The absolute folder notes go into; the default when none is set.
    pub folder: String,
    /// The file name pattern.
    pub file_name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotesFolderChange {
    /// An absolute path on the server.
    pub folder: String,
}

fn notes_view(settings: &Settings) -> Result<NotesSettingsView, ApiError> {
    let folder = notes_folder(settings).ok_or_else(|| {
        ApiError::new(
            ErrorCode::Internal,
            "The server has no home folder and no notes.folder is set.",
        )
    })?;
    Ok(NotesSettingsView {
        folder: folder.to_string_lossy().into_owned(),
        file_name: NoteFileName::pattern(settings.notes.file_name).to_owned(),
    })
}

pub(crate) fn settings_failure(error: &SettingsError) -> ApiError {
    match error {
        SettingsError::Invalid { field, reason } => {
            ApiError::new(ErrorCode::InvalidParams, format!("{field}: {reason}"))
        }
        SettingsError::StaleWrite => ApiError::new(
            ErrorCode::Conflict,
            "The settings changed while saving. Try again.",
        ),
        SettingsError::KeyFile { .. }
        | SettingsError::KeyFileMode { .. }
        | SettingsError::Seal { .. }
        | SettingsError::Open { .. }
        | SettingsError::DesktopFile { .. }
        | SettingsError::McFile { .. }
        | SettingsError::Repository(_) => {
            tracing::warn!("settings call failed");
            ApiError::new(
                ErrorCode::Internal,
                "The settings store failed. The server log has the kind.",
            )
        }
    }
}

/// The notes folder and file name pattern.
#[utoipa::path(
    get,
    path = "/settings/notes",
    tag = "settings",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The notes settings", body = NotesSettingsView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
    )
)]
pub async fn get_notes(State(app): State<AppState>) -> Result<Json<NotesSettingsView>, ApiError> {
    let settings = app
        .settings
        .settings()
        .await
        .map_err(|error| settings_failure(&error))?;
    Ok(Json(notes_view(&settings)?))
}

/// Points new notes at another folder. Notes already written stay where they are.
#[utoipa::path(
    put,
    path = "/settings/notes",
    tag = "settings",
    security(("bearer" = [])),
    request_body = NotesFolderChange,
    responses(
        (status = 200, description = "The notes settings after the change", body = NotesSettingsView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 409, description = "The settings changed while saving", body = ApiError),
        (status = 422, description = "The folder is not an absolute path", body = ApiError),
    )
)]
pub async fn put_notes(
    State(app): State<AppState>,
    body: Result<Json<NotesFolderChange>, JsonRejection>,
) -> Result<Json<NotesSettingsView>, ApiError> {
    let Json(change) = body.map_err(|rejection| body_refused(&rejection))?;
    app.settings
        .execute(SettingsCommand::SetField(FieldChange::NotesFolder(
            PathBuf::from(change.folder),
        )))
        .await
        .map_err(|error| settings_failure(&error))?;
    app.agent_health.reset();
    let saved = app
        .settings
        .settings()
        .await
        .map_err(|error| settings_failure(&error))?;
    Ok(Json(notes_view(&saved)?))
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Ready,
    SignedOut,
    Missing,
    /// The runner started but the check failed for another reason.
    Failing,
    /// The first check since the server started, or since the model changed, is running.
    Checking,
}

/// Who pays for the runner's runs, as `claude auth status` reports it.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentBilling {
    /// A Claude plan.
    Plan,
    /// An API account: each run costs money.
    ApiAccount,
    SignedOut,
}

impl From<ClaudeBilling> for AgentBilling {
    fn from(billing: ClaudeBilling) -> Self {
        match billing {
            ClaudeBilling::Plan => Self::Plan,
            ClaudeBilling::ApiAccount => Self::ApiAccount,
            ClaudeBilling::SignedOut => Self::SignedOut,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentHealthView {
    pub runner: String,
    pub status: AgentStatus,
    pub checked_at: Timestamp,
    /// `null` while the first check runs, or when `claude auth status` gave no answer.
    #[schema(required = true)]
    pub billing: Option<AgentBilling>,
}

pub(crate) fn agent_status(outcome: HealthOutcome) -> AgentStatus {
    match outcome {
        HealthOutcome::Ready => AgentStatus::Ready,
        HealthOutcome::Failing(Failure::NotInstalled) => AgentStatus::Missing,
        HealthOutcome::Failing(Failure::SignIn) => AgentStatus::SignedOut,
        HealthOutcome::Failing(
            Failure::Environment(_)
            | Failure::RateLimit
            | Failure::Unavailable
            | Failure::Exited
            | Failure::Timeout
            | Failure::TurnTimeout
            | Failure::Truncated
            | Failure::InvalidReply
            | Failure::Rejected,
        ) => AgentStatus::Failing,
    }
}

/// The summary runner's last check, at most 5 minutes old. The check is one tiny model call; it
/// runs in the background, and the first answer after a start or a model change is `checking`.
#[utoipa::path(
    get,
    path = "/agents/health",
    tag = "settings",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The runner's state", body = AgentHealthView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no read scope", body = ApiError),
        (status = 422, description = "llm.model is not a known model", body = ApiError),
    )
)]
pub async fn agents_health(State(app): State<AppState>) -> Result<Json<AgentHealthView>, ApiError> {
    let settings = app
        .settings
        .settings()
        .await
        .map_err(|error| settings_failure(&error))?;
    let model = match settings.llm.model.as_deref() {
        None => ClaudeModel::default(),
        Some(name) => name.parse().map_err(|error| {
            ApiError::new(ErrorCode::InvalidParams, format!("llm.model: {error}"))
        })?,
    };
    let target = HealthTarget {
        model,
        effort: lifefs_agents::ClaudeEffort::from(settings.llm.effort),
        profile: ClaudeProfile::from_config_dir(settings.llm.claude_config_dir.as_deref()),
    };
    Ok(Json(app.agent_health.current(&target)))
}
