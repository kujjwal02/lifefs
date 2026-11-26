//! The owner's settings the desktop Settings writes: which model writes notes, the owner's name
//! and time zone, and the Drive copy and local purge switches. `GET /settings` reads them;
//! `PATCH /settings` takes one closed [`SettingChange`] and runs it as one settings command.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use lifefs_agents::ClaudeModel;
use lifefs_core::RecordingsKeeper;
use lifefs_settings::{FieldChange, LlmProvider, Settings, SettingsCommand};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::google_routes::accounts_failure;
use super::settings::settings_failure;
use crate::access::{ApiRoute, SettingsRoute};
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::{AppState, guarded};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::GetOwnerSettings),
            routes!(get_owner_settings),
        ))
        .merge(guarded(
            ApiRoute::Settings(SettingsRoute::ChangeOwnerSetting),
            routes!(change_owner_setting),
        ))
}

/// The provider that writes notes, as `llm.provider` names it.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LlmProviderName {
    /// A signed-in Claude Code. The only provider with a runner today.
    ClaudeCode,
    /// The Anthropic API with `llm_api_key`. No runner yet: notes fail with "Needs you".
    Anthropic,
    /// An `OpenAI` Chat Completions endpoint with `llm_api_key`. No runner yet.
    OpenaiCompatible,
}

const fn provider_name(provider: LlmProvider) -> LlmProviderName {
    match provider {
        LlmProvider::ClaudeCode => LlmProviderName::ClaudeCode,
        LlmProvider::Anthropic => LlmProviderName::Anthropic,
        LlmProvider::OpenaiCompatible => LlmProviderName::OpenaiCompatible,
    }
}

/// The Claude Code model aliases. Each follows the newest model of its family.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeCodeModel {
    Opus,
    Sonnet,
    Haiku,
}

impl ClaudeCodeModel {
    const fn alias(self) -> ClaudeModel {
        match self {
            Self::Opus => ClaudeModel::Opus,
            Self::Sonnet => ClaudeModel::Sonnet,
            Self::Haiku => ClaudeModel::Haiku,
        }
    }
}

/// The model that writes notes, as stored.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LlmView {
    /// Absent: notes carry only the transcript.
    pub provider: Option<LlmProviderName>,
    /// The provider's default when absent. For `claude-code` one of `opus`, `sonnet`, `haiku`;
    /// another stored name makes the notes step say "Needs you".
    pub model: Option<String>,
    /// `openai-compatible` only.
    pub base_url: Option<String>,
}

/// Whether an account keeps recordings in its Drive. `media.archive_enabled` needs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveAccountState {
    Chosen,
    NotChosen,
}

const fn archive_account_state(keeper: &RecordingsKeeper) -> ArchiveAccountState {
    match keeper {
        RecordingsKeeper::Account(_) => ArchiveAccountState::Chosen,
        RecordingsKeeper::NoAccount => ArchiveAccountState::NotChosen,
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OwnerSettingsView {
    pub llm: LlmView,
    /// The name that replaces the owner's speaker label in notes.
    pub my_name: Option<String>,
    /// The IANA zone the owner set for note names and dates. Absent: the server's default.
    pub time_zone: Option<String>,
    /// The IANA zone notes use now: `time_zone`, else the server's default.
    pub time_zone_in_effect: String,
    /// Copies finished call media to the Drive of the account that keeps recordings.
    pub media_archive_enabled: bool,
    /// Lets the Mac delete a call's local media after its retention, once Drive holds a copy.
    pub media_purge_enabled: bool,
    pub archive_account: ArchiveAccountState,
}

/// The model that writes notes, one shape per provider.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(tag = "provider", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LlmChoice {
    /// Notes carry only the transcript.
    Off,
    ClaudeCode {
        /// Absent: `sonnet`.
        model: Option<ClaudeCodeModel>,
    },
    Anthropic {
        /// Absent: the provider's default.
        model: Option<String>,
    },
    OpenaiCompatible {
        /// An https URL, or http on localhost.
        base_url: String,
        model: String,
    },
}

/// One setting to change. `null` clears `my_name` and `time_zone`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(
    tag = "field",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum SettingChange {
    /// Moving to another provider or base URL deletes the stored `llm_api_key`.
    Llm(LlmChoice),
    MyName(Option<String>),
    TimeZone(Option<String>),
    /// Turning it on needs an account that keeps recordings.
    MediaArchiveEnabled(bool),
    MediaPurgeEnabled(bool),
}

fn owner_view(settings: &Settings, keeper: &RecordingsKeeper) -> OwnerSettingsView {
    OwnerSettingsView {
        llm: LlmView {
            provider: settings.llm.provider.map(provider_name),
            model: settings.llm.model.clone(),
            base_url: settings.llm.base_url.clone(),
        },
        my_name: settings.my_name.clone(),
        time_zone: settings.time_zone.clone(),
        time_zone_in_effect: settings.time_zone_in_effect().to_owned(),
        media_archive_enabled: settings.media.archive_enabled,
        media_purge_enabled: settings.media.purge_enabled,
        archive_account: archive_account_state(keeper),
    }
}

fn llm_command(choice: LlmChoice) -> SettingsCommand {
    let (provider, base_url, model) = match choice {
        LlmChoice::Off => (None, None, None),
        LlmChoice::ClaudeCode { model } => (
            Some(LlmProvider::ClaudeCode),
            None,
            model.map(|model| model.alias().as_str().to_owned()),
        ),
        LlmChoice::Anthropic { model } => (Some(LlmProvider::Anthropic), None, model),
        LlmChoice::OpenaiCompatible { base_url, model } => (
            Some(LlmProvider::OpenaiCompatible),
            Some(base_url),
            Some(model),
        ),
    };
    SettingsCommand::ChangeLlmEndpoint {
        provider,
        base_url,
        model,
    }
}

fn command(change: SettingChange) -> SettingsCommand {
    let trimmed = |text: Option<String>| text.map(|text| text.trim().to_owned());
    let field = match change {
        SettingChange::Llm(choice) => return llm_command(choice),
        SettingChange::MyName(name) => FieldChange::MyName(trimmed(name)),
        SettingChange::TimeZone(zone) => FieldChange::TimeZone(trimmed(zone)),
        SettingChange::MediaArchiveEnabled(is_enabled) => {
            FieldChange::MediaArchiveEnabled(is_enabled)
        }
        SettingChange::MediaPurgeEnabled(is_enabled) => FieldChange::MediaPurgeEnabled(is_enabled),
    };
    SettingsCommand::SetField(field)
}

/// The settings the desktop Settings shows for notes, storage and the owner.
#[utoipa::path(
    get,
    path = "/settings",
    tag = "settings",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The owner's settings", body = OwnerSettingsView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
    )
)]
pub async fn get_owner_settings(
    State(app): State<AppState>,
) -> Result<Json<OwnerSettingsView>, ApiError> {
    let settings = app
        .settings
        .settings()
        .await
        .map_err(|error| settings_failure(&error))?;
    let keeper = app
        .google
        .recordings_keeper()
        .await
        .map_err(accounts_failure)?;
    Ok(Json(owner_view(&settings, &keeper)))
}

/// Changes one setting. Each change is one revision-checked write.
#[utoipa::path(
    patch,
    path = "/settings",
    tag = "settings",
    security(("bearer" = [])),
    request_body = SettingChange,
    responses(
        (status = 200, description = "The owner's settings after the change", body = OwnerSettingsView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 409, description = "The settings changed while saving, or the Drive copy switch has no account that keeps recordings", body = ApiError),
        (status = 422, description = "The body is not a known change, or the value does not validate; the message names the field", body = ApiError),
    )
)]
pub async fn change_owner_setting(
    State(app): State<AppState>,
    body: Result<Json<SettingChange>, JsonRejection>,
) -> Result<Json<OwnerSettingsView>, ApiError> {
    let Json(change) = body.map_err(|rejection| body_refused(&rejection))?;
    let changes_runner = matches!(change, SettingChange::Llm(_));
    let keeper = app
        .google
        .recordings_keeper()
        .await
        .map_err(accounts_failure)?;
    // The archive uploads to the keeper's Drive. Removing the keeper turns the archive off in
    // the keeper's own transaction, so only the turn-on needs this check.
    if matches!(change, SettingChange::MediaArchiveEnabled(true))
        && keeper == RecordingsKeeper::NoAccount
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "No Google account keeps recordings. Choose one in Settings, Storage, then turn this on.",
        ));
    }
    app.settings
        .execute(command(change))
        .await
        .map_err(|error| settings_failure(&error))?;
    if changes_runner {
        app.agent_health.reset();
    }
    let saved = app
        .settings
        .settings()
        .await
        .map_err(|error| settings_failure(&error))?;
    Ok(Json(owner_view(&saved, &keeper)))
}
