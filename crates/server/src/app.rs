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
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouter};
use utoipa_axum::routes;

use crate::access::{ApiRoute, DriveRoute, NotesRoute};
use crate::agent_health::AgentHealthCache;
use crate::api_error::{ApiError, ErrorCode};
use crate::call_port::CallStore;
use crate::guard::guard;
use crate::job_port::JobControl;
use crate::reminder_port::ReminderStore;
use crate::routes::drive_token;
use crate::routes::{
    calls, debug_bundle, health, jobs, journey, observations, reminders, search, settings,
    source_pause, sources, stt_proxy,
};
use crate::routes::{export, meeting_notes, meeting_writes, meetings, notes, owner_notes};
use crate::routes::{people, speakers};
use crate::store_port::ServerStore;
use lifefs_server_config::LogsConfig;

/// What every handler shares.
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn ServerStore>,
    pub jobs: Arc<dyn JobControl>,
    pub calls: Arc<dyn CallStore>,
    pub reminders: Arc<dyn ReminderStore>,
    pub media: Arc<dyn crate::media::MediaStore>,
    pub settings: Arc<SettingsService<Store>>,
    /// The meeting library, note revisions and exports, for the routes, the MCP tools and Ask.
    pub library: Arc<dyn crate::library_port::MeetingLibrary>,
    /// Recorded on the meeting a call's end creates.
    pub pipeline_version: PipelineVersion,
    pub started_at: Timestamp,
    pub agent_health: Arc<AgentHealthCache>,
    /// Where the server's log goes, for the debug bundle's log lines.
    pub logs: LogsConfig,
    pub ask: Arc<crate::ask::AskService>,
    /// The pool the speakers pipeline reads and writes people and speakers through.
    pub speaker_store: Store,
    pub backups: Arc<crate::routes::backups::ServerBackups>,
    pub drive_tokens: Arc<drive_token::DriveTokenLimit>,
    pub drive_stream: Arc<crate::drive_stream::DriveStream>,
    /// The Google accounts: their uses, grants, health and the recordings keeper.
    pub google: Arc<lifefs_google_accounts::GoogleAccounts>,
    /// The one Google sign-in the app may have open.
    pub sign_ins: Arc<lifefs_google_accounts::SignIns>,
}

/// The `OpenAPI` name of the bearer scheme every route lists.
pub const BEARER_SCHEME: &str = "bearer";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "lifefs",
        description = "The lifefs server API. Every route needs `Authorization: Bearer lfs_<token>` \
            but the Drive stream route, which takes a stream ticket in its `ticket` query. \
            A route lists the token scopes it accepts; `admin` opens every bearer route, \
            `agent_control` includes `agent_read`, and `main_window` opens the routes the \
            desktop's main window calls."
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

/// One route in its own router, so its guard layer sees only its own `ApiRoute`.
pub(crate) fn guarded(
    route: ApiRoute,
    handler: UtoipaMethodRouter<AppState>,
) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(handler)
        .route_layer(middleware::from_fn_with_state(route, guard))
}

fn intake_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::Health, routes!(health::health)))
        .merge(guarded(
            ApiRoute::PutObservation,
            routes!(observations::put_observation),
        ))
        .merge(guarded(ApiRoute::Search, routes!(search::search)))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(stt_proxy::deepgram_listen))
                // An audio file is larger than axum's 2 MiB default.
                .layer(DefaultBodyLimit::max(stt_proxy::MAX_BODY_BYTES))
                .layer(Extension(Arc::new(stt_proxy::SttProxyLimits::default())))
                .route_layer(middleware::from_fn_with_state(ApiRoute::SttDeepgram, guard)),
        )
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::Token),
            routes!(drive_token::drive_token),
        ))
        .merge(guarded(
            ApiRoute::Drive(DriveRoute::Connection),
            routes!(drive_token::drive_connection),
        ))
}

fn job_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::ListJobs, routes!(jobs::list_jobs)))
        .merge(guarded(
            ApiRoute::JobTransitions,
            routes!(jobs::job_transitions),
        ))
        .merge(guarded(ApiRoute::RetryJob, routes!(jobs::retry_job)))
        .merge(guarded(ApiRoute::Journey, routes!(journey::journey)))
        .merge(guarded(
            ApiRoute::DebugBundle,
            routes!(debug_bundle::debug_bundle),
        ))
}

fn call_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::LiveCalls, routes!(calls::live_calls)))
        .merge(guarded(ApiRoute::RecentCalls, routes!(calls::recent_calls)))
        .merge(guarded(
            ApiRoute::CallTransitions,
            routes!(calls::call_transitions),
        ))
        .merge(guarded(ApiRoute::StopCall, routes!(calls::stop_call)))
}

fn source_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::SourceHealth,
            routes!(sources::sources_health),
        ))
        .merge(guarded(
            ApiRoute::SourceConnections,
            routes!(sources::source_connections),
        ))
        .merge(guarded(
            ApiRoute::PutReaderState,
            routes!(sources::put_reader_state),
        ))
        .merge(guarded(
            ApiRoute::PauseSource,
            routes!(source_pause::pause_source),
        ))
        .merge(guarded(
            ApiRoute::ResumeSource,
            routes!(source_pause::resume_source),
        ))
}

fn settings_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::GetNotesSettings,
            routes!(settings::get_notes),
        ))
        .merge(guarded(
            ApiRoute::PutNotesSettings,
            routes!(settings::put_notes),
        ))
        .merge(guarded(
            ApiRoute::AgentsHealth,
            routes!(settings::agents_health),
        ))
}

fn reminder_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::DueReminders,
            routes!(reminders::due_reminders),
        ))
        .merge(guarded(
            ApiRoute::ClaimReminder,
            routes!(reminders::claim_reminder),
        ))
        .merge(guarded(
            ApiRoute::ReminderOutcome,
            routes!(reminders::report_reminder_outcome),
        ))
}

fn ask_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::Mcp, routes!(crate::mcp::server::mcp)))
        .merge(guarded(
            ApiRoute::CreateChat,
            routes!(crate::routes::ask::create_chat),
        ))
        .merge(guarded(
            ApiRoute::ListChats,
            routes!(crate::routes::ask::list_chats),
        ))
        .merge(guarded(
            ApiRoute::ChatHistory,
            routes!(crate::routes::ask::chat_history),
        ))
        .merge(guarded(
            ApiRoute::DeleteChat,
            routes!(crate::routes::ask::delete_chat),
        ))
        .merge(guarded(
            ApiRoute::StartChatTurn,
            routes!(crate::routes::ask::start_turn),
        ))
        .merge(guarded(
            ApiRoute::StopChatTurn,
            routes!(crate::routes::ask::stop_turn),
        ))
}

fn people_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(ApiRoute::ListPeople, routes!(people::get_people)))
        .merge(guarded(
            ApiRoute::CreatePerson,
            routes!(people::post_person),
        ))
        .merge(guarded(
            ApiRoute::RenamePerson,
            routes!(people::patch_person),
        ))
        .merge(guarded(
            ApiRoute::DeletePerson,
            routes!(people::delete_person_route),
        ))
        .merge(guarded(
            ApiRoute::MeetingSpeakers,
            routes!(speakers::meeting_speakers),
        ))
        .merge(guarded(
            ApiRoute::AssignSpeaker,
            routes!(speakers::assign_meeting_speaker),
        ))
        .merge(guarded(
            ApiRoute::MarkSpeakerUnknown,
            routes!(speakers::mark_meeting_speaker_unknown),
        ))
        .merge(guarded(
            ApiRoute::MergeSpeakers,
            routes!(speakers::merge_meeting_speakers),
        ))
        .merge(guarded(
            ApiRoute::ForgetVoice,
            routes!(people::delete_person_voice),
        ))
}

fn media_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::CallMedia,
            routes!(crate::media::routes::call_media),
        ))
        .merge(guarded(
            ApiRoute::MediaPurgeDue,
            routes!(crate::media::routes::media_purge_due),
        ))
        .merge(guarded(
            ApiRoute::MediaPurgeKept,
            routes!(crate::media::routes::media_purge_kept),
        ))
        .merge(crate::drive_stream::routes())
}

fn backup_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::CreateBackup,
            routes!(crate::routes::backups::create_backup),
        ))
        .merge(guarded(
            ApiRoute::VerifyBackup,
            routes!(crate::routes::backups::verify_backup),
        ))
        .merge(guarded(
            ApiRoute::ListBackups,
            routes!(crate::routes::backups::list_backups),
        ))
        .merge(guarded(
            ApiRoute::GetBackup,
            routes!(crate::routes::backups::get_backup),
        ))
}

fn library_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(guarded(
            ApiRoute::ListMeetings,
            routes!(meetings::list_meetings),
        ))
        .merge(guarded(
            ApiRoute::GetMeeting,
            routes!(meetings::get_meeting),
        ))
        .merge(guarded(
            ApiRoute::MeetingByCallFolder,
            routes!(meetings::meeting_by_call_folder),
        ))
        .merge(guarded(
            ApiRoute::MeetingTranscript,
            routes!(meetings::meeting_transcript),
        ))
        .merge(guarded(
            ApiRoute::ImportedRecording,
            routes!(crate::routes::imported_recording::imported_recording),
        ))
        .merge(guarded(
            ApiRoute::DeleteMeeting,
            routes!(meeting_writes::delete_meeting),
        ))
        .merge(guarded(
            ApiRoute::RestoreMeeting,
            routes!(meeting_writes::restore_meeting),
        ))
        .merge(guarded(
            ApiRoute::RenameMeeting,
            routes!(meeting_writes::rename_meeting),
        ))
        .merge(guarded(ApiRoute::GetMeetingNote, routes!(notes::get_note)))
        .merge(guarded(
            ApiRoute::Notes(NotesRoute::GetMeetingNotes),
            routes!(meeting_notes::get_meeting_notes),
        ))
        .merge(guarded(
            ApiRoute::EditMeetingNote,
            routes!(notes::edit_note),
        ))
        .merge(owner_notes::routes())
        .merge(guarded(
            ApiRoute::ExportMeetingNote,
            routes!(export::export_note),
        ))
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
        .merge(crate::routes::google_accounts::routes())
}

/// The served router.
pub fn router(app: AppState) -> Router {
    let (router, _openapi) = api_routes()
        .layer(Extension(crate::mcp::server::service(app.clone())))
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
