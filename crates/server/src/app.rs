//! The router and the `OpenAPI` document, built from one route list so the two cannot drift.

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::{Extension, Router, middleware};
use jiff::Timestamp;
use lifefs_core::PipelineVersion;
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::access::ApiRoute;
use crate::agent_health::AgentHealthCache;
use crate::api_error::{ApiError, ErrorCode};
use crate::call_port::CallStore;
use crate::config::LogsConfig;
use crate::guard::guard;
use crate::job_port::JobControl;
use crate::reminder_port::ReminderStore;
use crate::routes::drive_token;
use crate::routes::{people, speakers};
use crate::routes::{
    calls, debug_bundle, health, jobs, journey, observations, reminders, search, settings,
    source_switch, sources, stt_proxy,
};
use crate::routes::{export, meetings, notes};
use crate::store_port::ServerStore;

/// What every handler shares.
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn ServerStore>,
    pub jobs: Arc<dyn JobControl>,
    pub calls: Arc<dyn CallStore>,
    pub reminders: Arc<dyn ReminderStore>,
    pub media: Arc<dyn crate::media::MediaStore>,
    pub settings: Arc<SettingsService<Store>>,
    /// The meeting library, note revisions and exports.
    pub library: Store,
    /// Recorded on the meeting a call's end creates.
    pub pipeline_version: PipelineVersion,
    pub started_at: Timestamp,
    pub agent_health: Arc<AgentHealthCache>,
    /// Where the server's log goes, for the debug bundle's log lines.
    pub logs: LogsConfig,
    /// The meeting library, for the MCP tools and Ask.
    pub meetings: Arc<dyn crate::mcp::meeting_port::MeetingPort>,
    pub ask: Arc<crate::ask::AskService>,
    /// The pool the speakers pipeline reads and writes people and speakers through.
    pub speaker_store: Store,
    pub backups: Arc<crate::routes::backups::ServerBackups>,
}

/// The `OpenAPI` name of the bearer scheme every route lists.
pub const BEARER_SCHEME: &str = "bearer";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "lifefs",
        description = "The lifefs server API. Every route needs `Authorization: Bearer lfs_<token>`. \
            A route lists the token scopes it accepts; `admin` opens every route and \
            `agent_control` includes `agent_read`."
    ),
    modifiers(&BearerScheme),
    components(schemas(ApiError, ErrorCode))
)]
struct ApiDoc;

struct BearerScheme;

impl Modify for BearerScheme {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            BEARER_SCHEME,
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("lfs_<base64url secret>")
                    .build(),
            ),
        );
    }
}

// Each route sits in its own router, so its guard layer sees only its own `ApiRoute`.
fn intake_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(health::health))
                .route_layer(guarded(ApiRoute::Health)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(observations::put_observation))
                .route_layer(guarded(ApiRoute::PutObservation)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(search::search))
                .route_layer(guarded(ApiRoute::Search)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(stt_proxy::deepgram_listen))
                // An audio file is larger than axum's 2 MiB default.
                .layer(DefaultBodyLimit::max(stt_proxy::MAX_BODY_BYTES))
                .route_layer(guarded(ApiRoute::SttDeepgram)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(drive_token::drive_token))
                .route_layer(guarded(ApiRoute::DriveToken)),
        )
}

fn job_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(jobs::list_jobs))
                .route_layer(guarded(ApiRoute::ListJobs)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(jobs::job_transitions))
                .route_layer(guarded(ApiRoute::JobTransitions)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(jobs::retry_job))
                .route_layer(guarded(ApiRoute::RetryJob)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(journey::journey))
                .route_layer(guarded(ApiRoute::Journey)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(debug_bundle::debug_bundle))
                .route_layer(guarded(ApiRoute::DebugBundle)),
        )
}

fn call_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(calls::live_calls))
                .route_layer(guarded(ApiRoute::LiveCalls)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(calls::recent_calls))
                .route_layer(guarded(ApiRoute::RecentCalls)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(calls::call_transitions))
                .route_layer(guarded(ApiRoute::CallTransitions)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(calls::stop_call))
                .route_layer(guarded(ApiRoute::StopCall)),
        )
}

fn source_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(sources::sources_health))
                .route_layer(guarded(ApiRoute::SourceHealth)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(sources::source_connections))
                .route_layer(guarded(ApiRoute::SourceConnections)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(sources::put_reader_state))
                .route_layer(guarded(ApiRoute::PutReaderState)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(sources::get_reader_state))
                .route_layer(guarded(ApiRoute::GetReaderState)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(source_switch::pause_source))
                .route_layer(guarded(ApiRoute::PauseSource)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(source_switch::resume_source))
                .route_layer(guarded(ApiRoute::ResumeSource)),
        )
}

fn settings_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(settings::get_notes))
                .route_layer(guarded(ApiRoute::GetNotesSettings)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(settings::put_notes))
                .route_layer(guarded(ApiRoute::PutNotesSettings)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(settings::agents_health))
                .route_layer(guarded(ApiRoute::AgentsHealth)),
        )
}

fn reminder_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(reminders::due_reminders))
                .route_layer(guarded(ApiRoute::DueReminders)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(reminders::claim_reminder))
                .route_layer(guarded(ApiRoute::ClaimReminder)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(reminders::report_reminder_outcome))
                .route_layer(guarded(ApiRoute::ReminderOutcome)),
        )
}

fn ask_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::mcp::server::mcp))
                .route_layer(guarded(ApiRoute::Mcp)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::routes::ask::create_chat))
                .route_layer(guarded(ApiRoute::CreateChat)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::routes::ask::start_turn))
                .route_layer(guarded(ApiRoute::StartChatTurn)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::routes::ask::stop_turn))
                .route_layer(guarded(ApiRoute::StopChatTurn)),
        )
}

fn people_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(people::get_people))
                .route_layer(guarded(ApiRoute::ListPeople)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(people::post_person))
                .route_layer(guarded(ApiRoute::CreatePerson)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(speakers::meeting_speakers))
                .route_layer(guarded(ApiRoute::MeetingSpeakers)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(speakers::assign_meeting_speaker))
                .route_layer(guarded(ApiRoute::AssignSpeaker)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(speakers::merge_meeting_speakers))
                .route_layer(guarded(ApiRoute::MergeSpeakers)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(people::delete_person_voice))
                .route_layer(guarded(ApiRoute::ForgetVoice)),
        )
}

fn media_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::media::routes::call_media))
                .route_layer(guarded(ApiRoute::CallMedia)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::media::routes::media_purge_due))
                .route_layer(guarded(ApiRoute::MediaPurgeDue)),
        )
}

fn backup_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::routes::backups::create_backup))
                .route_layer(guarded(ApiRoute::CreateBackup)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(crate::routes::backups::verify_backup))
                .route_layer(guarded(ApiRoute::VerifyBackup)),
        )
}

fn library_routes() -> OpenApiRouter<AppState> {
    let guarded = |route: ApiRoute| middleware::from_fn_with_state(route, guard);
    OpenApiRouter::new()
        .merge(
            OpenApiRouter::new()
                .routes(routes!(meetings::list_meetings))
                .route_layer(guarded(ApiRoute::ListMeetings)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(meetings::get_meeting))
                .route_layer(guarded(ApiRoute::GetMeeting)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(meetings::meeting_by_call_folder))
                .route_layer(guarded(ApiRoute::MeetingByCallFolder)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(meetings::meeting_transcript))
                .route_layer(guarded(ApiRoute::MeetingTranscript)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(meetings::delete_meeting))
                .route_layer(guarded(ApiRoute::DeleteMeeting)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(notes::get_note))
                .route_layer(guarded(ApiRoute::GetMeetingNote)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(notes::edit_note))
                .route_layer(guarded(ApiRoute::EditMeetingNote)),
        )
        .merge(
            OpenApiRouter::new()
                .routes(routes!(export::export_note))
                .route_layer(guarded(ApiRoute::ExportMeetingNote)),
        )
}

fn api_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(backup_routes())
        .merge(media_routes())
        .merge(intake_routes())
        .merge(job_routes())
        .merge(call_routes())
        .merge(source_routes())
        .merge(settings_routes())
        .merge(reminder_routes())
        .merge(ask_routes())
        .merge(people_routes())
        .merge(library_routes())
}

/// The served router.
pub fn router(app: AppState) -> Router {
    let (router, _openapi) = api_routes()
        .layer(Extension(app.clone()))
        .with_state(app)
        .split_for_parts();
    router
}

/// The `OpenAPI` document, as `openapi.json` holds it.
///
/// # Errors
/// When the document does not serialize, which a schema bug would cause.
pub fn openapi_json() -> Result<String, serde_json::Error> {
    api_routes().into_openapi().to_pretty_json()
}
