//! The router and the `OpenAPI` document, built from one route list so the two cannot drift.

use std::sync::Arc;

use axum::{Extension, Router, middleware};
use jiff::Timestamp;
use lifefs_core::PipelineVersion;
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouter};

use crate::access::ApiRoute;
use crate::agent_health::AgentHealthCache;
use crate::api_error::{ApiError, ErrorCode};
use crate::call_port::CallStore;
use crate::guard::guard;
use crate::job_port::JobControl;
use crate::reminder_port::ReminderStore;
use crate::routes::drive_token;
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
    /// The meeting pipeline the workers run, for the reprocess route.
    pub pipeline: lifefs_meetings::MeetingPipeline,
    pub started_at: Timestamp,
    pub agent_health: Arc<AgentHealthCache>,
    /// Where the server's log goes, for the debug bundle's log lines.
    pub logs: LogsConfig,
    pub ask: Arc<crate::ask::AskService>,
    /// The pool the speakers pipeline reads and writes people and speakers through.
    pub speaker_store: Store,
    /// The pool the tray summary reads through, in one transaction.
    pub tray_store: Store,
    pub backups: Arc<crate::routes::backups::ServerBackups>,
    pub drive_tokens: Arc<drive_token::DriveTokenLimit>,
    pub drive_stream: Arc<crate::drive_stream::DriveStream>,
    /// The Google accounts: their uses, grants, health and the recordings keeper.
    pub google: Arc<lifefs_google_accounts::GoogleAccounts>,
    /// The one Google sign-in the app may have open.
    pub sign_ins: Arc<lifefs_google_accounts::SignIns>,
    /// The sweep the timer runs; `POST /pipeline/sweep` runs it on request.
    pub pipeline_sweep: Arc<crate::pipeline_sweep::PipelineSweep>,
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

fn api_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(ApiDoc::openapi()).merge(crate::route_groups::all())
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
