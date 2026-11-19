//! `lifefs retry <job> | --failed [--kind <k>]`: queue failed or cancelled jobs again.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, Job, JobId, JobKind};
use lifefs_store::JobChange;

use crate::commands::jobs::parse_job_kind;
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("target").required(true).args(["job", "failed"])))]
pub(crate) struct Retry {
    /// The job to queue again. A cancelled job releases its meeting's hold.
    job: Option<i64>,
    /// Every failed job.
    #[arg(long)]
    failed: bool,
    /// With `--failed`: only jobs of this step.
    #[arg(long, requires = "failed", value_parser = parse_job_kind)]
    kind: Option<JobKind>,
}

impl RunCommand for Retry {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let store = context.store().await?;
        // Each job goes through `core::step` with `ManualRetry`. A single job the table does
        // not allow is an error; `--failed` takes failed jobs only. The retry of a cancelled
        // job releases its meeting's hold, which queues every job the cancel stopped, so each
        // one is listed.
        let changes = match self.job {
            Some(job) => {
                let retried = store.retry_job(JobId::from_i64(job)).await?;
                std::iter::once(retried.asked)
                    .chain(retried.released)
                    .collect()
            }
            None => store.retry_failed(self.kind).await?,
        };
        write_changes(&changes, std::io::stdout().lock())?;
        Ok(ExitCode::SUCCESS)
    }
}

/// `job 42: failed (transient) -> queued`, then a count.
fn write_changes(changes: &[JobChange], mut out: impl Write) -> std::io::Result<()> {
    for change in changes {
        writeln!(
            out,
            "job {}: {} -> {}",
            change.job,
            state_label(&change.before.state),
            state_label(&change.after.state),
        )?;
    }
    writeln!(out, "queued {} jobs again", changes.len())
}

fn state_label(state: &Job) -> String {
    match state {
        Job::Failed { kind, .. } => format!("failed ({})", kind.as_str()),
        Job::Queued
        | Job::Leased { .. }
        | Job::WaitingRetry { .. }
        | Job::Succeeded
        | Job::Cancelled => state.kind().as_str().to_owned(),
    }
}
