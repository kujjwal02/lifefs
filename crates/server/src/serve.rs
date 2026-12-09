//! The composition root: telemetry, the store, the router, the job workers with the meeting
//! steps, the lease sweeper, the idle call sweeper and the pipeline sweep under one shutdown
//! signal.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{LEASE_RENEW_INTERVAL, ObservationId, PipelineVersion, SWEEP_INTERVAL};
use lifefs_meetings::MeetingPipeline;
use lifefs_settings::{SecretKey, SettingsService};
use lifefs_store::{RETRY_DELAY_VARIABLE, RetryDelayOverride, Store};
use telemetry::{LogSink, Service, TelemetryConfig};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::app::{AppState, router};
use crate::call_sweeper::CallSweeper;
use crate::database::ServerDatabase;
use crate::lease_sweeper::{LEASE_SWEEP_INTERVAL, LeaseSweeper};
use crate::meeting_steps::MeetingStep;
use crate::pipeline_sweep::PipelineSweep;
use crate::postgres_store::PostgresStore;
pub use crate::shutdown::StopWhen;
use crate::shutdown::shutdown_signal;
use crate::store_port::{ServerStore, StoreError};
use crate::worker::{StepHandlers, Worker};
use lifefs_server_config::{LogsConfig, SecretsKeyOrigin, ServerConfig};

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("telemetry did not start: {0}")]
    Telemetry(#[from] telemetry::InitError),
    #[error("the store did not open: {0}")]
    Store(#[from] lifefs_store::Error),
    #[error("the dev retry delay was not read: {0}")]
    RetryDelay(lifefs_store::Error),
    #[error("cannot listen on the configured address: {0}")]
    Listen(std::io::Error),
    #[error("the server stopped with an error: {0}")]
    Serve(std::io::Error),
    #[error("the pipeline deploy check failed: {0}")]
    Deploy(StoreError),
    #[error("the backup service did not start: {0}")]
    Backup(#[from] lifefs_backup::BackupError),
    #[error("the chat turns a server stop left open could not be ended: {0}")]
    ChatRecovery(StoreError),
    #[error("the crate version is not a pipeline version: {0}")]
    PipelineVersion(#[from] lifefs_core::InvalidPipelineVersion),
    #[error("the embedded database did not start: {0}")]
    EmbeddedDatabase(#[from] lifefs_embedded_postgres::PostgresError),
    #[error("the desktop app's tokens could not be issued: {0}")]
    AppTokens(#[from] crate::app_tokens::AppTokenError),
    #[error("the Google accounts did not start: {0}")]
    GoogleAccounts(#[from] lifefs_google_accounts::AccountsError),
}

/// Starts telemetry, the database, the store and the app's tokens, then serves until a stop.
/// Telemetry first, so every later failure is logged. An embedded database stops after the
/// server stops, on a failed start too.
///
/// # Errors
/// [`ServeError`] naming the step that failed.
pub async fn run(
    config: ServerConfig,
    secret_key: SecretKey,
    key_origin: SecretsKeyOrigin,
    stop_when: StopWhen,
) -> Result<(), ServeError> {
    start_telemetry(&config)?;
    // Reading every dump folder's size is file I/O.
    tokio::task::spawn_blocking(telemetry::prune_own_dump_folder);
    match key_origin {
        SecretsKeyOrigin::Loaded => {}
        SecretsKeyOrigin::Created => tracing::info!("created the secrets key for a new database"),
    }
    // Listening from the start: a stop during the database start or the migrations is kept,
    // and the start ends at the next step instead of serving.
    let stop = CancellationToken::new();
    tokio::spawn({
        let stop = stop.clone();
        async move {
            shutdown_signal(stop_when).await;
            stop.cancel();
        }
    });
    let database = ServerDatabase::start(&config.database).await?;
    let served = open_and_serve(config, &database, secret_key, &stop).await;
    database.stop().await;
    served
}

async fn open_and_serve(
    config: ServerConfig,
    database: &ServerDatabase,
    secret_key: SecretKey,
    stop: &CancellationToken,
) -> Result<(), ServeError> {
    if stop.is_cancelled() {
        return Ok(());
    }
    let store = open_store(&config, database).await?;
    if let Some(token_dir) = &config.token_dir {
        crate::app_tokens::issue_missing(&store, token_dir).await?;
    }
    if stop.is_cancelled() {
        return Ok(());
    }
    let tools = PgTools {
        pg_bin_dir: config
            .backups
            .pg_bin_dir
            .clone()
            .or_else(|| database.pg_bin_dir()),
        database_url: database.url().to_owned(),
    };
    serve(config, store, secret_key, &tools, stop.clone()).await
}

/// Where backups find the database and the Postgres tools.
struct PgTools {
    pg_bin_dir: Option<PathBuf>,
    database_url: String,
}

fn start_telemetry(config: &ServerConfig) -> Result<(), ServeError> {
    let log_sink = match &config.logs {
        LogsConfig::Stderr => LogSink::Stderr,
        LogsConfig::DailyFiles { dir } => LogSink::DailyFiles { dir: dir.clone() },
    };
    let panic_dump_dir = match &config.logs {
        LogsConfig::Stderr => None,
        LogsConfig::DailyFiles { dir } => Some(dir.join("dumps")),
    };
    telemetry::init(TelemetryConfig {
        service: Service::Server,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink,
        panic_dump_dir,
    })?;
    Ok(())
}

/// Connects and migrates.
async fn open_store(config: &ServerConfig, database: &ServerDatabase) -> Result<Store, ServeError> {
    let store = Store::connect(database.url())
        .await?
        .with_call_limits(config.calls.limits())
        .with_retry_delay(dev_retry_delay()?);
    for unreadable in store.migrate().await? {
        log_unpinned_call(&unreadable);
    }
    match database {
        ServerDatabase::External { .. } => {}
        // The app ships pgvector; the owner of an external Postgres updates its extensions.
        ServerDatabase::Embedded(_) => store.update_vector_extension().await?,
    }
    Ok(store)
}

/// The dev-run retry delay from `LIFEFS_RETRY_DELAY_S`. A release build ignores the variable so an
/// installed app always keeps the retry schedule. A bad value stops the start, naming the variable,
/// before any job can fail on it.
fn dev_retry_delay() -> Result<Option<RetryDelayOverride>, ServeError> {
    if !cfg!(debug_assertions) {
        return Ok(None);
    }
    std::env::var(RETRY_DELAY_VARIABLE)
        .ok()
        .map(|seconds| RetryDelayOverride::from_seconds_text(&seconds))
        .transpose()
        .map_err(ServeError::RetryDelay)
}

/// A confirmed call the naming pin backfill left open (decision 98): one of its stored lines
/// does not parse. The server starts anyway; the ids find the line, and no content is logged.
fn log_unpinned_call(unreadable: &lifefs_store::call_audio::UnreadablePinLine) {
    // A bad value that is no line body names no line, so the call's line is logged alone.
    let lines: Vec<Option<ObservationId>> = if unreadable.observations.is_empty() {
        vec![None]
    } else {
        unreadable.observations.iter().copied().map(Some).collect()
    };
    for line in lines {
        tracing::error!(
            error.kind = "naming_pin_line_unreadable",
            call.id = %unreadable.call,
            observation.id = line.map(tracing::field::display),
            "a confirmed call's naming line is not pinned: a stored value does not parse"
        );
    }
}

/// Job workers, each running one job at a time. Two, so one slow step (a long transcription, an
/// extraction that waits on the model) does not hold up every other meeting. Not more: a settings
/// save can queue every old note's extraction at once, and that many model calls together hit
/// the provider's rate limit together. A meeting still runs one job at a time
/// (`Store::lease_next`).
const PIPELINE_WORKERS: usize = 2;

/// Runs the deploy check, then serves until a stop with the job workers, the lease sweeper, the
/// idle call sweeper and the pipeline sweep beside it.
async fn serve(
    config: ServerConfig,
    store: Store,
    secret_key: SecretKey,
    tools: &PgTools,
    shutdown: CancellationToken,
) -> Result<(), ServeError> {
    let settings = Arc::new(SettingsService::new(store.clone(), secret_key));
    let meetings = store.clone();
    let store = Arc::new(PostgresStore(store));
    let pipeline_version = PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?;
    deploy(store.as_ref(), &pipeline_version).await?;
    let app = app_state(
        &config,
        tools,
        &store,
        &meetings,
        &settings,
        &pipeline_version,
    )?;
    // Before the router serves, so no chat request meets a turn a server stop left open.
    app.ask
        .recover_interrupted()
        .await
        .map_err(ServeError::ChatRecovery)?;
    let (stop, stopping) = watch::channel(false);
    let sweeper_tasks = spawn_sweepers(&config, &store, &app, &pipeline_version, &stop);
    let handlers = MeetingStep {
        pipeline: app.pipeline.clone(),
        settings,
        store: store.clone(),
    }
    .register(StepHandlers::none());
    let worker_tasks: Vec<JoinHandle<()>> = (0..PIPELINE_WORKERS)
        .map(|_| {
            let worker = Worker {
                store: store.clone(),
                handlers: handlers.clone(),
                pipeline_version: pipeline_version.clone(),
                poll_interval: Duration::from_millis(config.worker.poll_interval_ms),
                renew_interval: LEASE_RENEW_INTERVAL,
            };
            tokio::spawn(worker.run(stopping.clone()))
        })
        .collect();
    let served = serve_http(config.listen_addr, app, shutdown).await;
    let _was_stopping = stop.send(true);
    let mut is_clean_stop = true;
    for task in worker_tasks.into_iter().chain(sweeper_tasks) {
        is_clean_stop &= task.await.is_ok();
    }
    log_stopped(is_clean_stop);
    served
}

/// The handlers' shared state. One Postgres store serves every port.
fn app_state(
    config: &ServerConfig,
    tools: &PgTools,
    store: &Arc<PostgresStore>,
    meetings: &Store,
    settings: &Arc<SettingsService<Store>>,
    pipeline_version: &PipelineVersion,
) -> Result<AppState, ServeError> {
    let google = Arc::new(lifefs_google_accounts::GoogleAccounts::new(
        meetings.clone(),
        settings.clone(),
    )?);
    tokio::spawn(Arc::clone(&google).reconcile_at_start());
    let sign_ins = Arc::<lifefs_google_accounts::SignIns>::default();
    let drive_stream = Arc::new(crate::drive_stream::DriveStream::new(google.clone()));
    tokio::spawn(crate::google_client_change::forget_on_client_change(
        google.subscribe_client_changes(),
        Arc::clone(&sign_ins),
        Arc::clone(&drive_stream),
    ));
    let pipeline = MeetingPipeline::new(meetings.clone(), pipeline_version.clone());
    Ok(AppState {
        store: store.clone(),
        jobs: store.clone(),
        calls: store.clone(),
        reminders: Arc::new(meetings.clone()),
        media: store.clone(),
        backups: Arc::new(crate::routes::backups::ServerBackups {
            service: lifefs_backup::BackupService::start(
                meetings.clone(),
                &tools.database_url,
                &config.backup_dir(),
                tools.pg_bin_dir.as_deref(),
            )?,
        }),
        settings: settings.clone(),
        library: store.clone(),
        pipeline_version: pipeline_version.clone(),
        pipeline: pipeline.clone(),
        started_at: Timestamp::now(),
        agent_health: Arc::default(),
        logs: config.logs.clone(),
        ask: Arc::new(crate::ask::AskService::new(
            Arc::new(meetings.clone()),
            settings.clone(),
            crate::ask::runners::AskRunners::new(),
        )),
        speaker_store: meetings.clone(),
        tray_store: meetings.clone(),
        drive_tokens: Arc::default(),
        drive_stream,
        pipeline_sweep: Arc::new(PipelineSweep::new(
            pipeline,
            meetings.clone(),
            store.clone(),
            settings.clone(),
            google.clone(),
            SWEEP_INTERVAL,
        )),
        google,
        sign_ins,
    })
}

/// The loops beside the worker: idle calls, expired leases, and broken chains with calendar
/// pulls. Each stops when `stop` flips.
fn spawn_sweepers(
    config: &ServerConfig,
    store: &Arc<PostgresStore>,
    app: &AppState,
    pipeline_version: &PipelineVersion,
    stop: &watch::Sender<bool>,
) -> [JoinHandle<()>; 4] {
    [
        tokio::spawn(
            crate::media::replay_job::MediaReplayJob {
                media: store.clone(),
                interval: crate::media::replay_job::REPLAY_SWEEP_INTERVAL,
            }
            .run(stop.subscribe()),
        ),
        tokio::spawn(
            CallSweeper {
                calls: store.clone(),
                pipeline_version: pipeline_version.clone(),
                interval: Duration::from_millis(config.calls.idle_sweep_interval_ms),
            }
            .run(stop.subscribe()),
        ),
        tokio::spawn(
            LeaseSweeper {
                store: store.clone(),
                pipeline_version: pipeline_version.clone(),
                interval: LEASE_SWEEP_INTERVAL,
            }
            .run(stop.subscribe()),
        ),
        tokio::spawn(Arc::clone(&app.pipeline_sweep).run(stop.subscribe())),
    ]
}

/// Runs once at start, after migrations: a new pipeline version gets another try at the jobs
/// an older version failed with `NeedsCodeFix` (decision 18).
async fn deploy(store: &dyn ServerStore, version: &PipelineVersion) -> Result<(), ServeError> {
    let requeued_count = store
        .deploy(version, &lifefs_meetings::unreadable_count)
        .await
        .map_err(ServeError::Deploy)?;
    log_deployed(requeued_count);
    Ok(())
}

fn log_deployed(requeued_count: u64) {
    tracing::info!(
        job.count = requeued_count,
        "pipeline version deployed; needs_code_fix jobs and unreadable-body transcripts from other versions queued again"
    );
}

async fn serve_http(
    listen_addr: std::net::SocketAddr,
    app: AppState,
    shutdown: CancellationToken,
) -> Result<(), ServeError> {
    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .map_err(ServeError::Listen)?;
    log_listening();
    axum::serve(listener, router(app))
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await
        .map_err(ServeError::Serve)
}

fn log_listening() {
    tracing::info!("server listening");
}

fn log_stopped(is_clean: bool) {
    if is_clean {
        log_clean_stop();
    } else {
        log_worker_panic();
    }
}

// One macro per function: with tracing's `log` feature each macro adds enough branches to push
// a function holding two over the cognitive complexity cap.
fn log_clean_stop() {
    tracing::info!("server stopped");
}

fn log_worker_panic() {
    tracing::warn!(
        error.kind = "background_task_panicked",
        "server stopped; the job worker or a sweeper panicked"
    );
}
