//! The job workers and the sweepers beside them, each stopped by the `stop` channel.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::{LEASE_RENEW_INTERVAL, PipelineVersion, SWEEP_INTERVAL};
use lifefs_meetings::MeetingPipeline;
use lifefs_server_config::ServerConfig;
use lifefs_store::Store;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::app::AppState;
use crate::call_sweeper::CallSweeper;
use crate::lease_sweeper::{LEASE_SWEEP_INTERVAL, LeaseSweeper};
use crate::pipeline_sweep::PipelineSweep;
use crate::postgres_store::PostgresStore;
use crate::worker::{StepHandlers, Worker};

/// Job workers, each running one job at a time. Two, so one slow step (a long transcription, an
/// extraction that waits on the model) does not hold up every other meeting. Not more: a settings
/// save can queue every old note's extraction at once, and that many model calls together hit
/// the provider's rate limit together. A meeting still runs one job at a time
/// (`Store::lease_next`).
const PIPELINE_WORKERS: usize = 2;

/// Starts the job workers. Each stops when `stopping` turns true.
pub(super) fn spawn_workers(
    config: &ServerConfig,
    store: &Arc<PostgresStore>,
    handlers: &StepHandlers,
    pipeline_version: &PipelineVersion,
    stopping: &watch::Receiver<bool>,
) -> Vec<JoinHandle<()>> {
    (0..PIPELINE_WORKERS)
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
        .collect()
}

/// The loops beside the worker: idle calls, expired leases, and broken chains with calendar
/// pulls. Each stops when `stop` flips.
pub(super) fn spawn_sweepers(
    config: &ServerConfig,
    store: &Arc<PostgresStore>,
    meetings: Store,
    app: &AppState,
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
                google: Arc::clone(&app.google),
                store: meetings,
                media: store.clone(),
                settings: Arc::clone(&app.settings),
                interval: SWEEP_INTERVAL,
            }
            .run(stop.subscribe()),
        ),
    ]
}
