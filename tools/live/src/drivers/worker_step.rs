//! The meeting pipeline's worker, one step at a time, with the real `MeetingPipeline::run_step`.
//! A scenario uses it to stop between steps, cancel a job mid-step, or break a table first.
//! No server may run on the same database: its worker would lease the jobs first.

use std::future::Future;
use std::path::PathBuf;
use std::str::FromStr as _;

use anyhow::bail;
use lifefs_core::{ClosedSet as _, JobId, JobKind, MeetingId, PipelineVersion};
use lifefs_meetings::{LeaseCheck, LeaseLost, MeetingPipeline, StepSettings};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::{ControlEvent, JobLease, Store};

use crate::narrate::say;

/// When the person's Cancel reaches the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CancelTiming {
    /// No Cancel: the step runs and its outcome is recorded.
    Never,
    /// After the lease and before the step runs, so the step finishes on a cancelled job, as a
    /// worker does before its next renewal.
    WhileStepRuns,
}

/// The extraction model for the `extract` step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Llm {
    /// No provider: `extract` fails as unconfigured.
    Unset,
    /// The signed-in Claude Code on this machine. It makes one real model call per extract.
    ClaudeCode,
}

/// How a leased step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepEnd {
    Succeeded,
    /// The step finished, and the store refused its success: the job left `leased` meanwhile.
    SucceedRefused,
    Failed,
}

struct LeaseHeld {
    store: Store,
    lease: JobLease,
}

impl LeaseCheck for LeaseHeld {
    fn confirm(&self) -> impl Future<Output = Result<(), LeaseLost>> + Send {
        let store = self.store.clone();
        let mut lease = self.lease.clone();
        async move { store.renew(&mut lease).await.map_err(|_refused| LeaseLost) }
    }
}

/// Leases the next due `kind` job, which must belong to `meeting`, runs the step and records its
/// outcome.
///
/// # Errors
/// No due job, a due job of another meeting, or a store error.
pub async fn step(
    store: &Store,
    meeting: MeetingId,
    kind: JobKind,
    cancel: CancelTiming,
    llm: Llm,
    notes_folder: PathBuf,
) -> anyhow::Result<StepEnd> {
    let version = PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?;
    let Some(lease) = store.lease_next(&[kind], &version).await? else {
        bail!("no {} job is due", kind.as_str());
    };
    let job = lease.job.as_i64();
    if lease.meeting != meeting {
        bail!(
            "leased job {job} of meeting {}, not {meeting}; the database holds other due jobs",
            lease.meeting
        );
    }
    say(format!(
        "leased job {job} {} revision {}",
        kind.as_str(),
        lease.input_revision.as_i64()
    ));
    match cancel {
        CancelTiming::Never => {}
        CancelTiming::WhileStepRuns => {
            let change = store.send(lease.job, ControlEvent::Cancel).await?;
            say(format!(
                "cancel job {job} while its step runs: {:?} -> {:?}",
                change.before.state.kind(),
                change.after.state.kind()
            ));
        }
    }
    run_and_record(store, &lease, llm, notes_folder, &version).await
}

/// Runs the leased step, then records its success or its fault.
async fn run_and_record(
    store: &Store,
    lease: &JobLease,
    llm: Llm,
    notes_folder: PathBuf,
    version: &PipelineVersion,
) -> anyhow::Result<StepEnd> {
    let mut settings = Settings::default();
    match llm {
        Llm::Unset => {}
        Llm::ClaudeCode => settings.llm.provider = Some(LlmProvider::ClaudeCode),
    }
    let step_settings = StepSettings {
        settings,
        notes_folder,
    };
    let pipeline = MeetingPipeline::new(store.clone(), version.clone());
    let held = LeaseHeld {
        store: store.clone(),
        lease: lease.clone(),
    };
    match pipeline
        .run_step(
            lease.kind,
            lease.meeting,
            lease.input_revision,
            &step_settings,
            &held,
        )
        .await
    {
        Ok(outcome) => {
            say(format!("step finished: {}", outcome.as_str()));
            match store.succeed(lease).await {
                Ok(()) => {
                    say("succeed recorded");
                    Ok(StepEnd::Succeeded)
                }
                Err(error) => {
                    say(format!("succeed refused: {error}"));
                    Ok(StepEnd::SucceedRefused)
                }
            }
        }
        Err(fault) => {
            // The fault kind only: the error text can quote a transcript.
            say(format!("step fault: {:?}", fault.failure));
            let job_state = store
                .fail(
                    lease,
                    fault.failure,
                    fault.cause,
                    &fault.error_text,
                    version,
                )
                .await?;
            say(format!("fail recorded: {:?}", job_state.kind()));
            Ok(StepEnd::Failed)
        }
    }
}

/// A person's Cancel on one job.
///
/// # Errors
/// The store refused it.
pub async fn cancel(store: &Store, job: JobId) -> anyhow::Result<()> {
    let change = store.send(job, ControlEvent::Cancel).await?;
    say(format!(
        "cancel job {}: {:?} -> {:?}",
        job.as_i64(),
        change.before.state.kind(),
        change.after.state.kind()
    ));
    Ok(())
}

/// Parses a job kind for clap, naming the valid options on error.
///
/// # Errors
/// The text is not a job kind.
pub fn parse_job_kind(text: &str) -> Result<JobKind, String> {
    JobKind::from_str(text).map_err(|error| error.to_string())
}
