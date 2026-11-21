//! The composition root: telemetry, the store, the router, the job worker with the meeting
//! steps, the lease sweeper, the idle call sweeper and the pipeline sweep under one shutdown
//! signal.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{LEASE_RENEW_INTERVAL, ObservationId, PipelineVersion, SWEEP_INTERVAL};
use lifefs_meetings::MeetingPipeline;
use lifefs_settings::{SecretKey, SettingsService};
use lifefs_store::Store;
use telemetry::{LogSink, Service, TelemetryConfig};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::app::{AppState, router};
use crate::call_sweeper::CallSweeper;
use crate::config::{LogsConfig, ServerConfig};
use crate::lease_sweeper::{LEASE_SWEEP_INTERVAL, LeaseSweeper};
use crate::meeting_steps::MeetingStep;
use crate::pipeline_sweep::PipelineSweep;
use crate::postgres_store::PostgresStore;
use crate::store_port::{ServerStore, StoreError};
use crate::worker::{StepHandlers, Worker};

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("telemetry did not start: {0}")]
    Telemetry(#[from] telemetry::InitError),
    #[error("the store did not open: {0}")]
    Store(#[from] lifefs_store::Error),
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
}

/// Starts telemetry, then the store. Telemetry first, so every later failure is logged.
///
/// # Errors
/// [`ServeError`] when telemetry, the database or its migrations fail.
pub async fn open_store(config: &ServerConfig) -> Result<Store, ServeError> {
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
    let store = Store::connect(config.database_url.as_str())
        .await?
        .with_call_limits(config.calls.limits());
    for unreadable in store.migrate().await? {
        log_unpinned_call(&unreadable);
    }
    Ok(store)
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

/// Runs the deploy check, then serves until SIGINT or SIGTERM with the
/// job worker, the lease sweeper, the idle call sweeper and the pipeline sweep beside it.
///
/// # Errors
/// [`ServeError`] when the deploy check fails, the address cannot be bound, or the server fails.
pub async fn serve(
    config: ServerConfig,
    store: Store,
    secret_key: SecretKey,
) -> Result<(), ServeError> {
    let settings = Arc::new(SettingsService::new(store.clone(), secret_key));
    let meetings = store.clone();
    let store = Arc::new(PostgresStore(store));
    let pipeline_version = PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?;
    deploy(store.as_ref(), &pipeline_version).await?;
    let app = app_state(&config, &store, &meetings, &settings, &pipeline_version)?;
    // Before the router serves, so no chat request meets a turn a server stop left open.
    app.ask
        .recover_interrupted()
        .await
        .map_err(ServeError::ChatRecovery)?;
    let (stop, stopping) = watch::channel(false);
    let pipeline = MeetingPipeline::new(meetings.clone(), pipeline_version.clone());
    let sweeper_tasks = spawn_sweepers(
        &config,
        &store,
        meetings,
        &settings,
        &pipeline,
        &pipeline_version,
        &stop,
    );
    let handlers = MeetingStep {
        pipeline,
        settings,
        store: store.clone(),
    }
    .register(StepHandlers::none());
    let worker = Worker {
        store,
        handlers,
        pipeline_version,
        poll_interval: Duration::from_millis(config.worker.poll_interval_ms),
        renew_interval: LEASE_RENEW_INTERVAL,
    };
    let worker_task = tokio::spawn(worker.run(stopping));
    let served = serve_http(config.listen_addr, app).await;
    let _was_stopping = stop.send(true);
    let mut is_clean_stop = worker_task.await.is_ok();
    for task in sweeper_tasks {
        is_clean_stop &= task.await.is_ok();
    }
    log_stopped(is_clean_stop);
    served
}

/// The handlers' shared state. One Postgres store serves every port.
fn app_state(
    config: &ServerConfig,
    store: &Arc<PostgresStore>,
    meetings: &Store,
    settings: &Arc<SettingsService<Store>>,
    pipeline_version: &PipelineVersion,
) -> Result<AppState, ServeError> {
    Ok(AppState {
        store: store.clone(),
        jobs: store.clone(),
        calls: store.clone(),
        reminders: Arc::new(meetings.clone()),
        media: store.clone(),
        backups: Arc::new(crate::routes::backups::ServerBackups {
            service: lifefs_backup::BackupService::start(
                meetings.clone(),
                config.database_url.as_str(),
                &config.backup_dir(),
                config.backups.pg_bin_dir.as_deref(),
            )?,
        }),
        settings: settings.clone(),
        library: store.clone(),
        pipeline_version: pipeline_version.clone(),
        started_at: Timestamp::now(),
        agent_health: Arc::default(),
        logs: config.logs.clone(),
        ask: Arc::new(crate::ask::AskService::new(
            Arc::new(meetings.clone()),
            settings.clone(),
            crate::ask::runners::AskRunners::new(),
        )),
        speaker_store: meetings.clone(),
        drive_tokens: Arc::default(),
    })
}

/// The loops beside the worker: idle calls, expired leases, and broken chains with calendar
/// pulls. Each stops when `stop` flips.
fn spawn_sweepers(
    config: &ServerConfig,
    store: &Arc<PostgresStore>,
    meetings: Store,
    settings: &Arc<SettingsService<Store>>,
    pipeline: &MeetingPipeline,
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
        tokio::spawn(
            PipelineSweep {
                pipeline: pipeline.clone(),
                store: meetings,
                media: store.clone(),
                settings: settings.clone(),
                interval: SWEEP_INTERVAL,
            }
            .run(stop.subscribe()),
        ),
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

async fn serve_http(listen_addr: std::net::SocketAddr, app: AppState) -> Result<(), ServeError> {
    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .map_err(ServeError::Listen)?;
    log_listening();
    axum::serve(listener, router(app))
        .with_graceful_shutdown(shutdown_signal())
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

async fn shutdown_signal() {
    let interrupt = tokio::signal::ctrl_c();
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            // Without a SIGTERM handler, SIGINT still stops the server.
            Err(_unavailable) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _interrupted = interrupt => {}
        () = terminate => {}
    }
}
