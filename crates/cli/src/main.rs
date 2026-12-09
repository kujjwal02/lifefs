//! `lifefs`: the command line for the job queue, search, agent checks and debug readers.

mod call_folder;
mod commands;
mod config;
mod drive_grant;
mod registry;
mod server_client;
mod shown_zone;
mod when;

use std::process::ExitCode;
use std::time::Instant;

use clap::{ArgMatches, CommandFactory as _, FromArgMatches as _, Parser};
use tracing::Instrument as _;

use crate::config::CliConfig;
use crate::registry::{Command, Context, RunCommand as _};

#[derive(Parser)]
#[command(name = "lifefs", version, about = "The lifefs command line")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

fn main() -> anyhow::Result<ExitCode> {
    let matches = Cli::command().get_matches();
    let command_path = command_path(&matches);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    let config = CliConfig::from_env()?;
    // Into the same folder as the desktop's and server's lines, so `debug timeline` shows the
    // CLI's runs beside theirs. Results and errors still print here.
    let _file_level = telemetry::init(telemetry::TelemetryConfig {
        service: telemetry::Service::Cli,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink: telemetry::LogSink::DailyFiles {
            dir: config.log_dir.clone(),
        },
        panic_dump_dir: Some(config.panic_dump_dir()),
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let context = Context { config };
    // Every line the command writes carries `cli.command` from this span.
    let span = tracing::info_span!("cli.command", cli.command = command_path.as_str());
    runtime.block_on(
        async {
            let started = Instant::now();
            let outcome = cli.command.run(&context).await;
            let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            match &outcome {
                Ok(_) => log_command_done(duration_ms),
                Err(_) => log_command_failed(duration_ms),
            }
            outcome
        }
        .instrument(span),
    )
}

/// The subcommand names from the root down, such as `tokens issue`. Never argument values.
fn command_path(matches: &ArgMatches) -> String {
    let mut names = Vec::new();
    let mut current = matches;
    while let Some((name, sub_matches)) = current.subcommand() {
        names.push(name);
        current = sub_matches;
    }
    names.join(" ")
}

// A span writes no line of its own outside a call or a pipeline run, so these events are the
// command's record in the log.
fn log_command_done(duration_ms: u64) {
    tracing::info!(duration_ms, "command done");
}

// The error text can quote stored content, so only stderr gets it.
fn log_command_failed(duration_ms: u64) {
    tracing::warn!(duration_ms, "command failed");
}
