//! `lifefs jobs [--failed] [--kind <k>]`: jobs with state, tries, last error and times in the server zone.

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{ClosedSet, Job, JobKind, JobState, RetryCounts, UnknownVariant};
use lifefs_settings::ServerZone;
use lifefs_store::{JobFilter, JobSummary};

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

/// The store returns at most this many jobs per listing.
const MAX_JOBS: u32 = 1000;

#[derive(clap::Args)]
pub(crate) struct Jobs {
    /// Only failed jobs.
    #[arg(long)]
    failed: bool,
    /// Only jobs of this step: `transcribe`, `match_calendar`, `extract` or `render_note`.
    #[arg(long, value_parser = parse_job_kind)]
    kind: Option<JobKind>,
    /// At most this many jobs, 1 to 1000, the least recently changed first.
    #[arg(long, default_value_t = MAX_JOBS, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_JOBS)))]
    limit: u32,
}

pub(crate) fn parse_job_kind(text: &str) -> Result<JobKind, UnknownVariant> {
    text.parse()
}

impl RunCommand for Jobs {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let filter = JobFilter {
            state: self.failed.then_some(JobState::Failed),
            kind: self.kind,
            limit: self.limit,
        };
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let jobs = store.list_jobs(filter).await?;
        let mut out = std::io::stdout().lock();
        write_jobs(&jobs, &zone, &mut out)?;
        if jobs.len() >= usize::try_from(self.limit)? {
            writeln!(
                out,
                "stopped at --limit {}; more jobs may match",
                self.limit
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// One head line per job, then indented lines for its wait, lease or failure, its tries and its
/// last error.
fn write_jobs(jobs: &[JobSummary], zone: &ServerZone, mut out: impl Write) -> std::io::Result<()> {
    if jobs.is_empty() {
        return writeln!(out, "no jobs");
    }
    writeln!(
        out,
        "{:>6}  {:<14}  {:<13}  {:>5}  {:<29}  meeting",
        "job", "kind", "state", "tries", "updated"
    )?;
    for job in jobs {
        writeln!(
            out,
            "{:>6}  {:<14}  {:<13}  {:>5}  {:<29}  {}",
            job.job,
            job.kind.as_str(),
            job.progress.state.kind().as_str(),
            total_tries(&job.progress.retry_counts),
            zone.stamp(job.updated_at),
            job.meeting,
        )?;
        if let Some(detail) = state_detail(&job.progress.state, zone) {
            writeln!(out, "        {detail}")?;
        }
        let tries = tries_detail(&job.progress.retry_counts);
        if !tries.is_empty() {
            writeln!(out, "        tries: {tries}")?;
        }
        if let Some(last_error) = &job.last_error {
            writeln!(out, "        last error: {last_error}")?;
        }
    }
    writeln!(out, "{} jobs", jobs.len())
}

fn state_detail(state: &Job, zone: &ServerZone) -> Option<String> {
    match state {
        Job::Leased {
            leased_at,
            expires_at,
            ..
        } => Some(format!(
            "leased at {}, lease ends {}",
            zone.stamp(*leased_at),
            zone.stamp(*expires_at)
        )),
        Job::WaitingRetry { wait, due_at } => Some(format!(
            "waiting ({}), due {}",
            wait.as_str(),
            zone.stamp(*due_at)
        )),
        Job::Failed {
            kind,
            pipeline_version,
        } => Some(format!(
            "failed: {} (pipeline {pipeline_version})",
            kind.as_str()
        )),
        Job::Queued | Job::Succeeded | Job::Cancelled => None,
    }
}

fn total_tries(counts: &RetryCounts) -> u32 {
    counts
        .transient
        .saturating_add(counts.network)
        .saturating_add(counts.resource_held)
        .saturating_add(counts.out_of_run_time)
        .saturating_add(counts.lease_expiries)
}

/// The counters that are not zero, such as `transient 2, network 1`.
fn tries_detail(counts: &RetryCounts) -> String {
    let RetryCounts {
        transient,
        network,
        resource_held,
        out_of_run_time,
        lease_expiries,
    } = *counts;
    [
        ("transient", transient),
        ("network", network),
        ("resource_held", resource_held),
        ("out_of_run_time", out_of_run_time),
        ("lease_expired", lease_expiries),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(name, count)| format!("{name} {count}"))
    .collect::<Vec<_>>()
    .join(", ")
}
