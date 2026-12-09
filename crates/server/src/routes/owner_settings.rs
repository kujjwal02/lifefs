//! The owner's settings the desktop Settings writes: which model writes notes, the owner's name
//! and time zone, the local purge switch and the Drive folder. The Drive copy is no setting: `GET /google/accounts`
//! and `PUT /google/drive-copy` hold it. `GET /settings` reads them;
//! `PATCH /settings` takes one closed [`SettingChange`] and runs it as one settings command.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use lifefs_agents::ClaudeModel;
use lifefs_settings::{
    DEFAULT_TIME_ZONE, FieldChange, LlmProvider, ServerZone, Settings, SettingsCommand,
    SettingsError,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::settings::settings_failure;
use crate::access::{ApiRoute, SettingsRoute};
use crate::api_error::{ApiError, ClosedInput, body_refused_among};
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

/// The Claude Code model aliases. Each follows the newest model of its family.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema, strum::VariantNames)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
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
    pub provider: Option<LlmProvider>,
    /// The provider's default when absent. For `claude-code` one of `opus`, `sonnet`, `haiku`;
    /// another stored name makes the notes step say "Needs you".
    pub model: Option<String>,
    /// Set only by an imported `openai-compatible` provider.
    pub base_url: Option<String>,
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
    /// The zone notes use while `time_zone` is absent. The field shows it as the fallback.
    pub default_time_zone: String,
    /// Lets the Mac delete a call's local media after its retention, once Drive holds a copy.
    /// Applies only while the Drive copy is on; off, no file is deleted whatever this says.
    pub media_purge_enabled: bool,
    /// The folder in My Drive new recordings go to.
    pub drive_root_folder: String,
}

/// The model that writes notes. Claude Code is the only provider with a runner, so it is the
/// only one a caller can choose.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema, strum::VariantNames)]
#[serde(tag = "provider", rename_all = "kebab-case", deny_unknown_fields)]
#[strum(serialize_all = "kebab-case")]
pub enum LlmChoice {
    /// Notes carry only the transcript.
    Off,
    ClaudeCode {
        /// Absent: `sonnet`.
        model: Option<ClaudeCodeModel>,
    },
}

/// One setting to change. `null` clears `my_name` and `time_zone`.
#[derive(Debug, Clone, Deserialize, ToSchema, strum::VariantNames)]
#[serde(
    tag = "field",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[strum(serialize_all = "snake_case")]
pub enum SettingChange {
    /// Moving to another provider or base URL deletes an imported `llm_api_key`.
    Llm(LlmChoice),
    MyName(Option<String>),
    TimeZone(Option<String>),
    MediaPurgeEnabled(bool),
    /// A folder name at the top of My Drive. Blank or a name with `/` is refused.
    DriveRootFolder(String),
}

/// The closed inputs of a [`SettingChange`]. serde reports a wrong `model` at `value`, since it
/// reads a change's value from buffered text, so that path names every field of the value.
fn closed_inputs() -> [ClosedInput; 3] {
    use strum::VariantNames as _;
    [
        ClosedInput::one_of("field", SettingChange::VARIANTS),
        ClosedInput::one_of("value.provider", LlmChoice::VARIANTS),
        ClosedInput::with_expected(
            "value",
            format!(
                "does not fit the field. For llm, `provider` must be one of: {} and `model` one of: {}.",
                LlmChoice::VARIANTS.join(", "),
                ClaudeCodeModel::VARIANTS.join(", ")
            ),
        ),
    ]
}

fn owner_view(settings: &Settings) -> OwnerSettingsView {
    OwnerSettingsView {
        llm: LlmView {
            provider: settings.llm.provider,
            model: settings.llm.model.clone(),
            base_url: settings.llm.base_url.clone(),
        },
        my_name: settings.my_name.clone(),
        time_zone: settings
            .time_zone
            .as_ref()
            .map(|zone| zone.name().to_owned()),
        time_zone_in_effect: settings.time_zone_in_effect().name().to_owned(),
        default_time_zone: DEFAULT_TIME_ZONE.to_owned(),
        media_purge_enabled: settings.media.purge_enabled,
        drive_root_folder: settings.drive.root_folder.clone(),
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
    };
    SettingsCommand::ChangeLlmEndpoint {
        provider,
        base_url,
        model,
    }
}

/// The command for `change`. The zone is checked here, where it enters, so the settings hold a
/// zone the database knows.
fn command(change: SettingChange) -> Result<SettingsCommand, SettingsError> {
    let trimmed = |text: Option<String>| text.map(|text| text.trim().to_owned());
    let field = match change {
        SettingChange::Llm(choice) => return Ok(llm_command(choice)),
        SettingChange::MyName(name) => FieldChange::MyName(trimmed(name)),
        SettingChange::TimeZone(zone) => FieldChange::TimeZone(
            trimmed(zone)
                .map(|name| ServerZone::parse("time_zone", &name))
                .transpose()?,
        ),
        SettingChange::MediaPurgeEnabled(is_enabled) => FieldChange::MediaPurgeEnabled(is_enabled),
        SettingChange::DriveRootFolder(folder) => {
            FieldChange::DriveRootFolder(folder.trim().to_owned())
        }
    };
    Ok(SettingsCommand::SetField(field))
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
    Ok(Json(owner_view(&settings)))
}

/// Changes one setting. Each change is one revision-checked write that runs again on newer settings after a lost race.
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
        (status = 409, description = "The settings changed while saving", body = ApiError),
        (status = 422, description = "The body is not a known change, or the value does not validate; the message names the field", body = ApiError),
    )
)]
pub async fn change_owner_setting(
    State(app): State<AppState>,
    body: Result<Json<SettingChange>, JsonRejection>,
) -> Result<Json<OwnerSettingsView>, ApiError> {
    let Json(change) =
        body.map_err(|rejection| body_refused_among(&rejection, &closed_inputs()))?;
    let changes_runner = matches!(change, SettingChange::Llm(_));
    let command = command(change).map_err(|error| settings_failure(&error))?;
    let saved = app
        .settings
        .execute(command)
        .await
        .map_err(|error| settings_failure(&error))?
        .settings;
    if changes_runner {
        app.agent_health.reset();
    }
    if saved.llm.provider.is_some() {
        // Off the request: the queue takes one transaction per meeting.
        tokio::spawn(async move { queue_transcript_only_notes(&app).await });
    }
    Ok(Json(owner_view(&saved)))
}

/// A note written while no model was set holds the transcript alone. Every save while a
/// provider is set queues each such note's extract job at once, which the job workers run; a
/// held meeting stays due for the pipeline sweep. The setting is saved already, so a failure
/// here is logged, and the next save or the owner's retry of the meeting's job tries again.
/// Behaviour from meeting-capture `crates/pipeline/src/lib.rs:188-195` and
/// `crates/app/src/settings_window.rs:357-362` at 9ea7e3a.
async fn queue_transcript_only_notes(app: &AppState) {
    match app.store.queue_transcript_only_notes().await {
        Ok(0) => {}
        Ok(count) => log_notes_queued(count),
        Err(error) => log_notes_not_queued(error.kind()),
    }
}

fn log_notes_queued(count: u64) {
    tracing::info!(
        meeting.count = count,
        "a model provider is set; transcript-only notes are queued for extraction"
    );
}

fn log_notes_not_queued(kind: &str) {
    tracing::warn!(
        error.kind = kind,
        "the transcript-only notes could not be queued for extraction"
    );
}
