//! `lifefs-live`: the live-run kit. `just live <command>` builds it with the server and the CLI
//! into one target folder, then runs it from the repo root.
//!
//! - `batch <step>...`: every listed scenario against one shared server and database.
//! - `sweep`: drop the databases of deleted worktrees.
//! - `run <scenario>`: one scenario, for debugging a step.
//! - `drive <driver>`: one driver against `DATABASE_URL`.

mod drivers;
mod evidence;
mod kit;
mod link;
mod live;
mod narrate;
mod postgres;
mod scenarios;
mod server;
mod wait;

use anyhow::Context as _;
use clap::Parser;
use lifefs_store::Store;

use crate::drivers::Driver;
use crate::scenarios::Scenario;

#[derive(Parser)]
#[command(
    about = "Live runs: a fresh database, the built server on short timers, scenarios and evidence"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Run each step, a quoted scenario line such as "pipeline-cancel --llm claude-code", against
    /// one shared server and database. Stops at the first failure.
    Batch {
        #[arg(required = true)]
        steps: Vec<String>,
    },
    /// Drop the template and run databases of worktrees that no longer exist.
    Sweep,
    /// Run one scenario.
    Run {
        #[command(subcommand)]
        scenario: Scenario,
    },
    /// Run one driver against the database in `DATABASE_URL`, migrating it first.
    Drive {
        #[command(subcommand)]
        driver: Driver,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Batch { steps } => kit::run_batch(&kit::parse_steps(&steps)?).await,
        Command::Sweep => kit::sweep_departed_worktrees().await,
        Command::Run { scenario } => kit::run_batch(&[scenario]).await,
        Command::Drive { driver } => {
            let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
            let store = Store::connect(&database_url).await?;
            store.migrate().await?;
            driver.drive(&store, &database_url).await
        }
    }
}
