//! Lease-loss drill on a dev database. Usage: `lease_drill <mode>` with `DATABASE_URL` set.
//!
//! - `expire`: once the step runs, the drill moves the job's `lease_expires_at` to 1 s from now.
//!   The next renewal is refused, and the step must stop at once.
//! - `run-time-over`: once the step runs, the drill moves `leased_at` 16 min back. The next
//!   renewal hits `MAX_RUN_TIME`, and the worker records an `out_of_run_time` failure.
//!
//! The drill renews every 3 s instead of 30 s and edits the job row by hand; production timings
//! (decision 25) stay as they are. It cancels every unfinished job first, so run it on a dev
//! database only.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{
    InputRevision, Job, JobEvent, JobKind, JobProgress, JobState, PipelineVersion, SourceKind,
    StepFailure,
};
use lifefs_server::postgres_store::PostgresStore;
use lifefs_server::store_port::{
    ActiveToken, JobLease, NewObservation, ObservationWrite, SearchHit, SearchQuery, ServerStore,
    StoreError,
};
use lifefs_server::worker::{StepError, StepHandler, StepHandlers, Worker};
use lifefs_store::{ControlEvent, JobFilter, NewMeeting, Recorded, SecretHash, Store};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

const DRILL_RENEW_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
enum Drill {
    Expire,
    RunTimeOver,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let drill = match std::env::args().nth(1).as_deref() {
        Some("expire") => Drill::Expire,
        Some("run-time-over") => Drill::RunTimeOver,
        other => anyhow::bail!("mode {other:?}; valid options: expire, run-time-over"),
    };
    let database_url = std::env::var("DATABASE_URL")?;
    let store = Store::connect(&database_url).await?;
    store.migrate().await?;
    let version = PipelineVersion::parse("lease-drill")?;
    let job = queue_one_job(&store, &version).await?;
    let pool = sqlx::PgPool::connect(&database_url).await?;

    let (started_tx, mut started_rx) = mpsc::channel(1);
    let (token_fired_tx, mut token_fired_rx) = mpsc::channel(1);
    let (renew_failed_tx, mut renew_failed_rx) = mpsc::channel(4);
    let worker = Worker {
        store: Arc::new(DrillStore {
            inner: PostgresStore(store.clone()),
            renew_failed: renew_failed_tx,
        }),
        handlers: StepHandlers::none().with(
            JobKind::Transcribe,
            Arc::new(EndlessStep {
                started: started_tx,
                token_fired: token_fired_tx,
            }),
        ),
        pipeline_version: version.clone(),
        poll_interval: Duration::from_millis(200),
        renew_interval: DRILL_RENEW_INTERVAL,
    };
    let (stop, stopping) = watch::channel(false);
    let worker_task = tokio::spawn(worker.run(stopping));

    started_rx.recv().await;
    say(&format!("{} step started on job {job}", Timestamp::now()))?;
    let edit = match drill {
        Drill::Expire => {
            "UPDATE jobs SET lease_expires_at = now() + interval '1 second' WHERE id = $1"
        }
        Drill::RunTimeOver => {
            "UPDATE jobs SET leased_at = now() - interval '16 minutes' WHERE id = $1"
        }
    };
    sqlx::query(edit).bind(job.as_i64()).execute(&pool).await?;
    say(&format!("{} job row edited", Timestamp::now()))?;

    measure(&mut renew_failed_rx, &mut token_fired_rx).await?;
    // Give the worker time to record the failure before reading the row.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _was_stopping = stop.send(true);
    worker_task.await?;
    report_job(&store, job, drill).await
}

/// Prints when the renewal failed, when the step's token fired, and the gap between them.
async fn measure(
    renew_failed_rx: &mut mpsc::Receiver<(Timestamp, StoreError)>,
    token_fired_rx: &mut mpsc::Receiver<Timestamp>,
) -> anyhow::Result<()> {
    let (renew_failed_at, error) = renew_failed_rx
        .recv()
        .await
        .ok_or_else(|| anyhow::anyhow!("the worker stopped before a renewal failed"))?;
    let token_fired_at = tokio::time::timeout(Duration::from_secs(5), token_fired_rx.recv())
        .await?
        .ok_or_else(|| anyhow::anyhow!("the step's token never fired"))?;
    say(&format!(
        "{renew_failed_at} renewal failed: {}",
        error.kind()
    ))?;
    say(&format!("{token_fired_at} step token fired"))?;
    let gap = token_fired_at.duration_since(renew_failed_at);
    say(&format!("gap from failed renewal to step stop: {gap:#}"))?;
    anyhow::ensure!(
        gap < jiff::SignedDuration::from_secs(2),
        "the step outlived the failed renewal by 2 s or more"
    );
    Ok(())
}

/// Prints the job's history and checks it holds the drill's event: a lease expiry, or a step
/// failure of kind `out_of_run_time`. The worker may lease the job again afterwards.
async fn report_job(store: &Store, job: lifefs_core::JobId, drill: Drill) -> anyhow::Result<()> {
    let history = store.job_history(job).await?;
    for transition in &history {
        say(&format!(
            "transition {} {} -> {} ({})",
            transition.at, transition.from, transition.to, transition.cause
        ))?;
    }
    let is_expected = |event: &JobEvent| match drill {
        Drill::Expire => matches!(event, JobEvent::LeaseExpired { .. }),
        Drill::RunTimeOver => matches!(
            event,
            JobEvent::StepFailed {
                failure: StepFailure::OutOfRunTime,
                ..
            }
        ),
    };
    anyhow::ensure!(
        history
            .iter()
            .any(|transition| is_expected(&transition.event)),
        "the history lacks the drill's event"
    );
    say("drill passed")
}

/// Cancels unfinished jobs and adds one queued transcribe job.
async fn queue_one_job(
    store: &Store,
    version: &PipelineVersion,
) -> anyhow::Result<lifefs_core::JobId> {
    for state in [JobState::Queued, JobState::Leased, JobState::WaitingRetry] {
        let filter = JobFilter {
            state: Some(state),
            kind: None,
            limit: 1000,
        };
        for job in store.list_jobs(filter).await? {
            store.send(job.job, ControlEvent::Cancel).await?;
        }
    }
    let meeting = store
        .add_meeting(&NewMeeting {
            source_kind: SourceKind::Meet,
            stream_key: format!("lease-drill-{}", Timestamp::now().as_millisecond()),
            title: Some("Lease drill".to_owned()),
            started_at: Timestamp::now(),
            input_revision: InputRevision::FIRST,
            pipeline_version: version.clone(),
        })
        .await?;
    let Recorded::Inserted(meeting) = meeting else {
        anyhow::bail!("the meeting existed already");
    };
    let job = store
        .add_job(
            meeting,
            JobKind::Transcribe,
            &JobProgress::queued(InputRevision::FIRST),
        )
        .await?;
    let Recorded::Inserted(job) = job else {
        anyhow::bail!("the job existed already");
    };
    Ok(job)
}

fn say(line: &str) -> anyhow::Result<()> {
    writeln!(std::io::stdout().lock(), "{line}")?;
    Ok(())
}

/// A step that never finishes. A task it spawned reports when the lease-lost token fires, as
/// a step's thread or child process would watch it.
struct EndlessStep {
    started: mpsc::Sender<()>,
    token_fired: mpsc::Sender<Timestamp>,
}

#[async_trait::async_trait]
impl StepHandler for EndlessStep {
    async fn run(
        &self,
        _lease: &JobLease,
        lease_lost: &CancellationToken,
    ) -> Result<(), StepError> {
        let lease_lost = lease_lost.clone();
        let token_fired = self.token_fired.clone();
        tokio::spawn(async move {
            lease_lost.cancelled().await;
            let _sent = token_fired.send(Timestamp::now()).await;
        });
        let _sent = self.started.send(()).await;
        std::future::pending().await
    }
}

/// Passes every call to Postgres and reports when a renewal fails.
struct DrillStore {
    inner: PostgresStore,
    renew_failed: mpsc::Sender<(Timestamp, StoreError)>,
}

#[async_trait::async_trait]
impl ServerStore for DrillStore {
    async fn check_reachable(&self) -> Result<(), StoreError> {
        self.inner.check_reachable().await
    }

    async fn active_token(&self, hash: &SecretHash) -> Result<Option<ActiveToken>, StoreError> {
        self.inner.active_token(hash).await
    }

    async fn put_observation(
        &self,
        observation: &NewObservation,
    ) -> Result<ObservationWrite, StoreError> {
        self.inner.put_observation(observation).await
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        self.inner.search(query).await
    }

    async fn lease_next(
        &self,
        kinds: &BTreeSet<JobKind>,
        version: &PipelineVersion,
    ) -> Result<Option<JobLease>, StoreError> {
        self.inner.lease_next(kinds, version).await
    }

    async fn renew(&self, lease: &mut JobLease) -> Result<(), StoreError> {
        let renewed = self.inner.renew(lease).await;
        if let Err(error) = renewed {
            let _sent = self.renew_failed.send((Timestamp::now(), error)).await;
        }
        renewed
    }

    async fn succeed(&self, lease: &JobLease) -> Result<(), StoreError> {
        self.inner.succeed(lease).await
    }

    async fn deploy(&self, version: &PipelineVersion) -> Result<u64, StoreError> {
        self.inner.deploy(version).await
    }

    async fn expire_leases(&self, version: &PipelineVersion) -> Result<u64, StoreError> {
        self.inner.expire_leases(version).await
    }

    async fn fail(
        &self,
        lease: &JobLease,
        failure: StepFailure,
        last_error: &str,
        version: &PipelineVersion,
    ) -> Result<Job, StoreError> {
        self.inner.fail(lease, failure, last_error, version).await
    }
}
