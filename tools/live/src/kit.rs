//! A batch: the scenario steps of a set of handoffs, in order, against one shared server and
//! database. It stops at the first failed step with the reason, and drops every database it made
//! whatever happened, including Ctrl-C and SIGTERM from `timeout`.

use std::path::PathBuf;

use anyhow::{Context as _, bail};
use jiff::Timestamp;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::live::Live;
use crate::narrate::{say, start_clock};
use crate::postgres::{RunDatabase, SharedPostgres, worktree_key};
use crate::scenarios::{Needs, Scenario};

struct Kit {
    bin_dir: PathBuf,
    batch_dir: PathBuf,
    postgres: SharedPostgres,
    /// Every database this batch made, so the cleanup finds them after a signal too.
    databases: Mutex<Vec<RunDatabase>>,
}

/// Runs `steps` from the repo root. Returns an error naming the first failed step.
///
/// # Errors
/// The setup failed, a step failed, or a signal stopped the batch.
pub async fn run_batch(steps: &[Scenario]) -> anyhow::Result<()> {
    start_clock();
    let repo = repo_root()?;
    let bin_dir = std::env::current_exe()?
        .parent()
        .context("the kit binary has no folder")?
        .to_owned();
    for binary in ["lifefs-server", "lifefs"] {
        if !bin_dir.join(binary).exists() {
            bail!(
                "{binary} is not built next to lifefs-live in {}; run `just live`",
                bin_dir.display()
            );
        }
    }
    let batch_dir = repo
        .join(".scratch/live")
        .join(Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string());
    say(format!(
        "batch of {} steps; run folder {}",
        steps.len(),
        batch_dir.display()
    ));
    let postgres = SharedPostgres::reach(&repo, &worktree_key(&repo)).await?;
    let swept = postgres.sweep_abandoned().await?;
    say(format!(
        "shared Postgres answers; dropped {swept} abandoned run databases"
    ));
    let kit = Kit {
        bin_dir,
        batch_dir,
        postgres,
        databases: Mutex::new(Vec::new()),
    };

    let outcome = tokio::select! {
        finished = kit.run_steps(steps) => finished,
        stopped = stop_signal() => Err(anyhow::anyhow!("stopped by {}", stopped?)),
    };
    for database in kit.databases.lock().await.drain(..) {
        if let Err(error) = kit.postgres.drop_database(&database).await {
            say(format!("could not drop {}: {error}", database.name));
        }
    }
    kit.postgres.close().await;
    match &outcome {
        Ok(()) => say(format!("batch passed: {} steps", steps.len())),
        Err(error) => say(format!("batch FAILED: {error:#}")),
    }
    outcome
}

/// Drops the databases of worktrees that no longer exist. A worktree counts as present when git
/// lists it or when it is a folder beside this one: the VM's copies are plain folders under one
/// parent, with no git worktree list.
///
/// # Errors
/// The repo root is wrong, git or Postgres failed.
pub async fn sweep_departed_worktrees() -> anyhow::Result<()> {
    start_clock();
    let repo = repo_root()?;
    let listed = tokio::process::Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .output()
        .await
        .context("running git worktree list")?;
    anyhow::ensure!(listed.status.success(), "git worktree list failed");
    let mut present: Vec<PathBuf> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect();
    if let Some(parent) = repo.parent() {
        for entry in std::fs::read_dir(parent)? {
            present.push(entry?.path());
        }
    }
    let live_keys: Vec<String> = present.iter().map(|path| worktree_key(path)).collect();
    let postgres = SharedPostgres::reach(&repo, &worktree_key(&repo)).await?;
    let dropped = postgres.sweep_departed(&live_keys).await?;
    postgres.close().await;
    say(format!(
        "dropped {dropped} databases of worktrees that no longer exist"
    ));
    Ok(())
}

fn repo_root() -> anyhow::Result<PathBuf> {
    let repo = std::env::current_dir()?;
    if !repo.join("compose.yaml").exists() {
        bail!(
            "run lifefs-live from the repo root: {} has no compose.yaml",
            repo.display()
        );
    }
    Ok(repo)
}

impl Kit {
    async fn run_steps(&self, steps: &[Scenario]) -> anyhow::Result<()> {
        let mut shared: Option<Live> = None;
        let mut outcome = Ok(());
        for (index, scenario) in steps.iter().enumerate() {
            let label = format!("step {}/{} {}", index + 1, steps.len(), scenario.name());
            say(format!("== {label}"));
            let started = Instant::now();
            let stepped = match scenario.needs() {
                Needs::SharedServer(timers) => match self.shared(&mut shared).await {
                    Ok(live) => match live.serve(timers).await {
                        Ok(()) => run_step(live, scenario).await,
                        Err(error) => Err(error),
                    },
                    Err(error) => Err(error),
                },
                Needs::OwnDatabase => self.on_own_database(index, scenario).await,
            };
            if let Err(error) = stepped {
                outcome = Err(error.context(format!(
                    "{label} failed after {} s",
                    started.elapsed().as_secs()
                )));
                break;
            }
            say(format!(
                "== {label} passed in {} s",
                started.elapsed().as_secs()
            ));
        }
        if let Some(live) = shared {
            live.close().await;
        }
        outcome
    }

    /// The batch's shared database and server, opened by the first step that needs them.
    async fn shared<'a>(&self, shared: &'a mut Option<Live>) -> anyhow::Result<&'a Live> {
        if shared.is_none() {
            *shared = Some(self.open(self.batch_dir.join("shared")).await?);
        }
        shared.as_ref().context("the shared run did not open")
    }

    async fn on_own_database(&self, index: usize, scenario: &Scenario) -> anyhow::Result<()> {
        let live = self
            .open(
                self.batch_dir
                    .join(format!("{}-{}", index + 1, scenario.name())),
            )
            .await?;
        let stepped = run_step(&live, scenario).await;
        live.close().await;
        stepped
    }

    async fn open(&self, run_dir: PathBuf) -> anyhow::Result<Live> {
        let made = Instant::now();
        let database = self.postgres.fresh_database().await?;
        say(format!(
            "database {} ready in {} ms",
            database.name,
            made.elapsed().as_millis()
        ));
        // Recorded before `Live::open` runs, so a signal or an error inside it still drops it.
        self.databases.lock().await.push(database.clone());
        Live::open(
            run_dir,
            self.bin_dir.clone(),
            &database,
            self.postgres.host_port()?,
        )
        .await
    }
}

/// Runs one scenario and turns failed checks into the step's error. Prints the server's new
/// ERROR lines for this step.
async fn run_step(live: &Live, scenario: &Scenario) -> anyhow::Result<()> {
    let errors_before = live.server_log()?.count_at("ERROR");
    let ran = scenario.run(live).await;
    let new_errors = live
        .server_log()?
        .count_at("ERROR")
        .saturating_sub(errors_before);
    say(format!("server ERROR lines in this step: {new_errors}"));
    ran?;
    let failed = live.take_failed_checks();
    if !failed.is_empty() {
        bail!("failed checks: {}", failed.join("; "));
    }
    Ok(())
}

async fn stop_signal() -> anyhow::Result<&'static str> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(tokio::select! {
        _interrupt = interrupt.recv() => "SIGINT",
        _terminate = terminate.recv() => "SIGTERM",
        _hangup = hangup.recv() => "SIGHUP",
    })
}

/// Parses step lines, one scenario each, as on the `run` command line.
///
/// # Errors
/// A line is not a scenario. The error names the line and the valid scenarios.
pub fn parse_steps(lines: &[String]) -> anyhow::Result<Vec<Scenario>> {
    #[derive(clap::Parser)]
    #[command(no_binary_name = true)]
    struct StepLine {
        #[command(subcommand)]
        scenario: Scenario,
    }
    let mut steps = Vec::new();
    for (number, line) in (1_usize..).zip(lines) {
        let parsed = <StepLine as clap::Parser>::try_parse_from(line.split_whitespace())
            .map_err(|error| anyhow::anyhow!("step {number} `{line}`: {}", error.render()))?;
        steps.push(parsed.scenario);
    }
    if steps.is_empty() {
        bail!("the batch lists no steps");
    }
    Ok(steps)
}
