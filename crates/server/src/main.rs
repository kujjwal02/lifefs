//! `lifefs-server`: the API server binary.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use lifefs_server::app::openapi_json;
use lifefs_server::serve::{StopWhen, run};
use lifefs_server_config::ServerConfig;

#[derive(Parser)]
#[command(name = "lifefs-server", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API and run the job worker until SIGINT or SIGTERM.
    Serve {
        #[arg(long)]
        config: PathBuf,
        /// Also stop when stdin closes. The desktop app starts the server with this.
        #[arg(long)]
        stop_when_stdin_closes: bool,
    },
    /// Write the `OpenAPI` document, which `packages/api-client` is generated from.
    WriteOpenapi { path: PathBuf },
    /// Read and validate a config file, then exit.
    CheckConfig {
        #[arg(long)]
        config: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let outcome = match Cli::parse().command {
        Command::Serve {
            config,
            stop_when_stdin_closes,
        } => {
            let stop_when = if stop_when_stdin_closes {
                StopWhen::SignalOrStdinClosed
            } else {
                StopWhen::Signal
            };
            run_serve(&config, stop_when).await
        }
        Command::WriteOpenapi { path } => write_openapi(&path),
        Command::CheckConfig { config } => ServerConfig::load(&config)
            .map(|_loaded| ())
            .map_err(|error| error.to_string()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Setup errors can come before telemetry starts; stderr always has a reader.
            let _written = writeln!(std::io::stderr().lock(), "lifefs-server: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run_serve(config_path: &Path, stop_when: StopWhen) -> Result<(), String> {
    // Loading the key checks it, so a bad key file stops the start (decision 28). The meeting
    // steps and the calendar pull read settings and secrets with it.
    let (config, secret_key, key_origin) =
        ServerConfig::load_for_serve(config_path).map_err(|error| error.to_string())?;
    run(config, secret_key, key_origin, stop_when)
        .await
        .map_err(|error| error.to_string())
}

fn write_openapi(path: &Path) -> Result<(), String> {
    let mut document = openapi_json().map_err(|error| format!("openapi: {error}"))?;
    document.push('\n');
    std::fs::write(path, document).map_err(|error| format!("{}: {error}", path.display()))
}
