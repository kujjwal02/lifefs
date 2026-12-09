//! The job worker: lease the next due job through the store, run its step while renewing the
//! lease, then report success or failure. One job at a time; the server runs two workers, and
//! the store leases one job per meeting at a time.
//!
//! The step stops the moment the lease is lost: when a renewal is refused, or when the lease
//! runs past its `expires_at` because renewals kept failing. The worker then drops the step's
//! future and fires the step's cancellation token, so work the step handed to a thread or a
//! child process stops too. Another worker may lease the job from then on.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt as _;
use jiff::Timestamp;
use lifefs_core::{ClosedSet, FailureCause, Job, JobKind, PipelineVersion, StepFailure};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use crate::store_port::{JobLease, ServerStore, StoreError};

/// Why a step did not succeed. `error_text` is compared with the job's previous error and kept
/// on the row; it is never logged.
#[derive(Debug, Clone)]
pub struct StepError {
    pub failure: StepFailure,
    /// Stored when the job ends `Failed`, so job reads tell an edits refusal from a fault.
    pub cause: FailureCause,
    pub error_text: String,
}

/// The `error_text` a run past `MAX_RUN_TIME` records.
const RUN_TIME_OVER_TEXT: &str = "the run passed its maximum run time";

/// Runs one pipeline step for a leased job. Pipelines implement it.
#[async_trait::async_trait]
pub trait StepHandler: Send + Sync + 'static {
    /// `lease_lost` fires when the worker loses the lease. The worker drops this future at the
    /// same moment, so only work the step spawned elsewhere needs to watch the token.
    async fn run(&self, lease: &JobLease, lease_lost: &CancellationToken) -> Result<(), StepError>;
}

/// The step handlers this server has, by job kind. The worker leases only these kinds, so a
/// job whose step is not built stays queued until a deploy registers its handler.
#[derive(Default, Clone)]
pub struct StepHandlers(BTreeMap<JobKind, Arc<dyn StepHandler>>);

impl StepHandlers {
    /// Phase 1 registers none, and the worker idles.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, kind: JobKind, handler: Arc<dyn StepHandler>) -> Self {
        self.0.insert(kind, handler);
        self
    }

    fn kinds(&self) -> BTreeSet<JobKind> {
        self.0.keys().copied().collect()
    }
}

pub struct Worker {
    pub store: Arc<dyn ServerStore>,
    pub handlers: StepHandlers,
    pub pipeline_version: PipelineVersion,
    pub poll_interval: Duration,
    /// `LEASE_RENEW_INTERVAL` in the server. The lease drill example sets a shorter one.
    pub renew_interval: Duration,
}

/// How a leased run ended.
enum RunEnd {
    /// The step returned while the lease held.
    Finished(Result<(), StepError>),
    /// A renewal was refused because the run passed `MAX_RUN_TIME`. The lease holds until it
    /// expires, so the run is recorded as a step failure.
    RunTimeOver,
    /// The lease expired or another event took the job. Nothing may be recorded.
    LeaseLost,
}

/// Why the lease keeper stopped renewing.
enum LeaseLoss {
    RunTimeOver,
    Lost,
}

impl Worker {
    /// Runs until `shutdown` turns true. A job running at shutdown is dropped; its lease
    /// expires and the sweeper queues it again.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let stopping = async move {
            let _stopped = shutdown.wait_for(|is_stopping| *is_stopping).await;
        };
        tokio::select! {
            () = stopping => {}
            () = self.work() => {}
        }
    }

    async fn work(&self) {
        let kinds = self.handlers.kinds();
        if kinds.is_empty() {
            log_no_handlers();
            return std::future::pending().await;
        }
        loop {
            let is_job_run = self.work_one(&kinds).await;
            if !is_job_run {
                tokio::time::sleep(self.poll_interval).await;
            }
        }
    }

    // Returns whether a job ran, so the loop sleeps only when none was due.
    async fn work_one(&self, kinds: &BTreeSet<JobKind>) -> bool {
        match self.store.lease_next(kinds, &self.pipeline_version).await {
            Ok(Some(lease)) => {
                let span = telemetry::spans::job_attempt_span(
                    &lease.job.to_string(),
                    lease.kind.as_str(),
                    lease.attempt,
                );
                self.run_leased(lease).instrument(span).await;
                true
            }
            Ok(None) => false,
            Err(error) => {
                log_store_error(error);
                false
            }
        }
    }

    async fn run_leased(&self, mut lease: JobLease) {
        let Some(handler) = self.handlers.0.get(&lease.kind).cloned() else {
            // The store leased a kind the worker did not ask for. Reporting nothing lets the
            // lease expire, and the sweeper queues the job again.
            log_unrequested_kind();
            return;
        };
        let reported = match self.run_renewing(handler.as_ref(), &mut lease).await {
            RunEnd::Finished(Ok(())) => self.store.succeed(&lease).await,
            RunEnd::Finished(Err(step_error)) => {
                self.report_failure(
                    &lease,
                    step_error.failure,
                    step_error.cause,
                    &step_error.error_text,
                )
                .await
            }
            RunEnd::RunTimeOver => {
                self.report_failure(
                    &lease,
                    StepFailure::OutOfRunTime,
                    FailureCause::Fault,
                    RUN_TIME_OVER_TEXT,
                )
                .await
            }
            RunEnd::LeaseLost => return,
        };
        if let Err(error) = reported {
            log_store_error(error);
        }
    }

    async fn report_failure(
        &self,
        lease: &JobLease,
        failure: StepFailure,
        cause: FailureCause,
        error_text: &str,
    ) -> Result<(), StoreError> {
        log_step_failed(failure);
        let job = self
            .store
            .fail(lease, failure, cause, error_text, &self.pipeline_version)
            .await?;
        // A try the schedule retries is routine; its dump would crowd out the failures that end a job.
        match job {
            Job::Failed { .. } => dump_failed_job_recorder(lease),
            Job::Queued
            | Job::Leased { .. }
            | Job::WaitingRetry { .. }
            | Job::Succeeded
            | Job::Cancelled => {}
        }
        Ok(())
    }

    /// Runs the step beside the lease keeper. When the keeper loses the lease, the step's
    /// future is dropped at once and its token has fired.
    async fn run_renewing(&self, handler: &dyn StepHandler, lease: &mut JobLease) -> RunEnd {
        // The step reads its own copy, so renewals can update `expires_at` on this one.
        let step_lease = lease.clone();
        let lease_lost = CancellationToken::new();
        // A panic fails this one job at once, with the panic place as its error, so the worker
        // keeps serving and the sweeper does not queue the same panic again five times.
        let step = AssertUnwindSafe(handler.run(&step_lease, &lease_lost))
            .catch_unwind()
            .map(|outcome| outcome.unwrap_or_else(|_payload| Err(panicked_step())));
        let keeper = self.keep_lease(lease, &lease_lost);
        tokio::select! {
            outcome = step => RunEnd::Finished(outcome),
            loss = keeper => {
                log_step_stopped();
                match loss {
                    LeaseLoss::RunTimeOver => RunEnd::RunTimeOver,
                    LeaseLoss::Lost => RunEnd::LeaseLost,
                }
            }
        }
    }

    /// Renews the lease every `renew_interval` until a renewal is refused or the lease runs
    /// out, then fires `lease_lost`. Never returns while the lease holds.
    async fn keep_lease(&self, lease: &mut JobLease, lease_lost: &CancellationToken) -> LeaseLoss {
        let mut renew_tick = tokio::time::interval(self.renew_interval);
        // The first tick fires at once; the lease is fresh.
        renew_tick.tick().await;
        let loss = loop {
            let expiry = tokio::time::sleep(until(lease.expires_at));
            let renewed = tokio::select! {
                () = expiry => {
                    log_store_error(StoreError::LeaseLost);
                    break LeaseLoss::Lost;
                }
                renewed = async {
                    renew_tick.tick().await;
                    self.store.renew(lease).await
                } => renewed,
            };
            match renewed {
                Ok(()) => {}
                Err(error @ StoreError::LeaseLost) => {
                    log_store_error(error);
                    break LeaseLoss::Lost;
                }
                Err(error @ StoreError::RunTimeOver) => {
                    log_store_error(error);
                    break LeaseLoss::RunTimeOver;
                }
                // The lease holds until `expires_at`; the next tick tries again.
                Err(error @ (StoreError::Unreachable | StoreError::Internal)) => {
                    log_store_error(error);
                }
            }
        };
        lease_lost.cancel();
        loss
    }
}

/// The stored error names the panic's place and never its message: a message can quote the
/// content a step was handling, such as the string a slice cut.
fn panicked_step() -> StepError {
    let error_text = match telemetry::take_panic_place() {
        Some(place) => format!("the step panicked at {place}"),
        None => "the step panicked".to_owned(),
    };
    StepError {
        failure: StepFailure::NeedsCodeFix,
        cause: FailureCause::Fault,
        error_text,
    }
}

/// The time left until `expires_at`, zero once it passed. `expires_at` is the database's clock.
/// The server reaches Postgres on its own host or over a tunnel, so the two clocks agree to well
/// under a renew interval.
fn until(expires_at: Timestamp) -> Duration {
    Duration::try_from(expires_at.duration_since(Timestamp::now())).unwrap_or(Duration::ZERO)
}

fn log_no_handlers() {
    tracing::info!("no step handlers are registered; the job worker idles");
}

fn log_unrequested_kind() {
    tracing::warn!(
        error.kind = "unrequested_job_kind",
        "the store leased a job kind with no handler"
    );
}

fn log_step_stopped() {
    tracing::info!("job lease lost; the step is stopped");
}

fn log_store_error(error: StoreError) {
    tracing::warn!(error.kind = error.kind(), "job store call failed");
}

fn log_step_failed(failure: StepFailure) {
    tracing::info!(error.kind = failure_kind(failure), "job step failed");
}

fn failure_kind(failure: StepFailure) -> &'static str {
    match failure {
        StepFailure::Transient => "transient",
        StepFailure::Network { .. } => "network",
        StepFailure::ResourceHeld => "resource_held",
        StepFailure::OutOfRunTime => "out_of_run_time",
        StepFailure::NeedsUser => "needs_user",
        StepFailure::NeedsCodeFix => "needs_code_fix",
    }
}

/// Writes the flight recorder to `<logs>/dumps/job-<id>`. The recorder holds the step's DEBUG
/// lines, which the log at INFO does not.
fn dump_failed_job_recorder(lease: &JobLease) {
    let folder_name = format!("job-{}", lease.job);
    tokio::task::spawn_blocking(move || {
        match telemetry::dump_recorder_in_dump_folder(
            &folder_name,
            telemetry::DumpReason::JobFailed,
        ) {
            Ok(_path) => {}
            // A server logging to stderr has no dump folder, by its own config.
            Err(telemetry::DumpError::NoDumpFolder) => {}
            Err(
                error @ (telemetry::DumpError::NotStarted
                | telemetry::DumpError::BadFolderName { .. }
                | telemetry::DumpError::Write { .. }),
            ) => tracing::warn!(exception.message = %error, "recorder.dump_failed"),
        }
        telemetry::prune_own_dump_folder();
    });
}
