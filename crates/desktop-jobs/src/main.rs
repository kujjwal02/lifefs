//! `lifefs-jobs`: the desktop job host. The app spawns it and restarts it when it exits. It runs
//! the queue's jobs one at a time, oldest first.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use lifefs_desktop_jobs::{AppLink, HostOptions, run_host};

#[derive(Parser)]
#[command(name = "lifefs-jobs", about = "Runs the desktop job queue")]
struct Arguments {
    /// The job queue's SQLite file.
    #[arg(long)]
    queue: PathBuf,
    /// The outbox's SQLite file.
    #[arg(long)]
    outbox: PathBuf,
    /// The folder the speech and diarise models are installed in.
    #[arg(long)]
    models: PathBuf,
    /// The lifefs server's base URL.
    #[arg(long)]
    server: String,
    /// A file that holds the device token. It is read before each request.
    #[arg(long)]
    device_token_file: PathBuf,
    /// The desktop app's settings file, which names the call language. Without it, calls are
    /// transcribed as English.
    #[arg(long)]
    desktop_settings: Option<PathBuf>,
    /// Stop when stdin reaches its end, and queue the running job again as not interrupted.
    /// The app holds stdin open and closes it at quit.
    #[arg(long)]
    stop_when_stdin_closes: bool,
    /// Write the log to `<dir>/jobs-<UTC date>.jsonl` instead of stderr. The app passes its
    /// log folder.
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// A panic dumps the flight recorder into a new folder here. The app passes its debug
    /// folder.
    #[arg(long)]
    debug_dir: Option<PathBuf>,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    if let Err(error) = init_logging(arguments.log_dir.clone(), arguments.debug_dir.clone()) {
        eprintln!("lifefs-jobs: {error}");
        return ExitCode::FAILURE;
    }
    let options = HostOptions {
        queue: arguments.queue,
        outbox: arguments.outbox,
        models: arguments.models,
        server: arguments.server,
        device_token_file: arguments.device_token_file,
        desktop_settings: arguments.desktop_settings,
        app_link: if arguments.stop_when_stdin_closes {
            AppLink::StdinPipe
        } else {
            AppLink::Detached
        },
    };
    match run_host(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error.kind = error.kind(), "the job host stopped");
            // The app keeps stderr out of the log; the full text helps a run by hand.
            eprintln!("lifefs-jobs: {error}");
            ExitCode::FAILURE
        }
    }
}

// The app passes both folders. Run by hand, the host logs to stderr. A log folder that will
// not open also falls back to stderr: a call's transcript must not fail over its log.
fn init_logging(
    log_dir: Option<PathBuf>,
    debug_dir: Option<PathBuf>,
) -> Result<(), telemetry::InitError> {
    let config = |log_sink, panic_dump_dir| telemetry::TelemetryConfig {
        service: telemetry::Service::Jobs,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink,
        panic_dump_dir,
    };
    // The host never changes its log level, so the level handle is dropped.
    match log_dir {
        Some(dir) => match telemetry::init(config(
            telemetry::LogSink::DailyFiles { dir: dir.clone() },
            debug_dir.clone(),
        )) {
            Err(telemetry::InitError::LogFile(error)) => {
                let file_level = telemetry::init(config(telemetry::LogSink::Stderr, debug_dir))?;
                tracing::warn!(
                    file.path = %dir.display(),
                    exception.message = %error,
                    "could not open the log folder; logging to stderr"
                );
                file_level
            }
            opened => opened?,
        },
        None => telemetry::init(config(telemetry::LogSink::Stderr, debug_dir))?,
    };
    Ok(())
}
