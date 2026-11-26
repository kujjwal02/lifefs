//! `lifefs-jobs`: the desktop job host. The app spawns it and restarts it when it exits. It runs
//! the queue's jobs one at a time, oldest first. `lifefs-jobs history` prints one job's state
//! changes, for a person who reads why a job is where it is.

use std::io::{BufRead as _, Read as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use lifefs_desktop_jobs::{AppLink, DesktopJobId, HostOptions, read_job_history, run_host};
use lifefs_device_token::{DeviceToken, DeviceTokenFile, DeviceTokenSource};

#[derive(Parser)]
#[command(
    name = "lifefs-jobs",
    about = "Runs the desktop job queue",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Arguments {
    /// With no command, the host runs.
    #[command(subcommand)]
    command: Option<Command>,
    /// Clap fills the host's required arguments only when no command is given.
    #[command(flatten)]
    host: Option<HostArguments>,
}

#[derive(Subcommand)]
enum Command {
    /// Prints the stored state changes of one job, oldest first, as UTC time, from state,
    /// event and to state.
    History {
        /// The job queue's SQLite file.
        // The host's own `--queue` takes the id `queue`; a second argument with it confuses clap.
        #[arg(long = "queue", id = "history_queue")]
        queue: PathBuf,
        /// The job's id, as the job list and the `job.id` log field name it.
        #[arg(long)]
        job: DesktopJobId,
    },
}

#[derive(clap::Args)]
struct HostArguments {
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
    #[arg(long, required_unless_present = "device_token_on_stdin")]
    device_token_file: Option<PathBuf>,
    /// Read the device token from the first line of stdin instead of a file. The app passes a
    /// token it keeps in the Keychain this way, so it never lands in a file or an argument.
    #[arg(
        long,
        conflicts_with = "device_token_file",
        requires = "stop_when_stdin_closes"
    )]
    device_token_on_stdin: bool,
    /// The desktop app's settings file, which names the call language. Without it, calls are
    /// transcribed as English.
    #[arg(long)]
    desktop_settings: Option<PathBuf>,
    /// The app's data folder, which holds the call log key. Each run's log lines carry its
    /// call as the `call.id` the app's lines carry.
    #[arg(long)]
    data_dir: PathBuf,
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
    match (arguments.command, arguments.host) {
        (Some(Command::History { queue, job }), _) => print_history(&queue, job),
        (None, Some(host)) => run(host),
        // Clap rejects a line with neither before this match; the arm keeps the match total.
        (None, None) => Arguments::command()
            .print_help()
            .map_or(ExitCode::FAILURE, |()| ExitCode::FAILURE),
    }
}

fn print_history(queue: &std::path::Path, job: DesktopJobId) -> ExitCode {
    let transitions = match read_job_history(queue, job) {
        Ok(transitions) => transitions,
        Err(error) => {
            eprintln!("lifefs-jobs: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    for transition in transitions {
        let written = writeln!(
            out,
            "{}\t{}\t{}\t{}",
            transition.at, transition.from_state, transition.event, transition.to_state
        );
        if written.is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn run(arguments: HostArguments) -> ExitCode {
    if let Err(error) = init_logging(arguments.log_dir.clone(), arguments.debug_dir.clone()) {
        eprintln!("lifefs-jobs: {error}");
        return ExitCode::FAILURE;
    }
    let Some(call_log_key) = load_call_log_key(&arguments.data_dir) else {
        return ExitCode::FAILURE;
    };
    let Some(device_token) = device_token_of(arguments.device_token_file.clone()) else {
        return ExitCode::FAILURE;
    };
    let options = host_options(arguments, call_log_key, device_token);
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

/// The key that hashes call keys in the log. `None` once the failure is logged.
fn load_call_log_key(data_dir: &std::path::Path) -> Option<telemetry::CallLogKey> {
    match telemetry::CallLogKey::load_or_create(data_dir) {
        Ok(call_log_key) => Some(call_log_key),
        Err(error) => {
            tracing::error!(exception.message = %error, "the job host has no call log key");
            eprintln!("lifefs-jobs: {error}");
            None
        }
    }
}

/// The token file, or the first line of stdin when no file is named. Read before the host's
/// quit watcher takes stdin. `None` once the failure is logged.
fn device_token_of(file: Option<PathBuf>) -> Option<DeviceTokenSource> {
    match file {
        Some(file) => Some(DeviceTokenSource::File(DeviceTokenFile::at(file))),
        None => stdin_token().map(DeviceTokenSource::Given),
    }
}

/// The most bytes read from the first line of stdin as a device token.
const MAX_STDIN_TOKEN_BYTES: u64 = 4096;

fn stdin_token() -> Option<DeviceToken> {
    let mut line = String::new();
    // A device token is far shorter, so a longer first line is not one and must not grow memory.
    if std::io::stdin()
        .lock()
        .take(MAX_STDIN_TOKEN_BYTES)
        .read_line(&mut line)
        .is_err()
    {
        tracing::error!(
            error.kind = "jobs.stdin_token_unreadable",
            "the device token on stdin could not be read"
        );
        return None;
    }
    DeviceToken::parse(&line)
        .inspect_err(|problem| {
            tracing::error!(
                error.kind = "jobs.stdin_token_unusable",
                "the device token on stdin is not usable: {problem}"
            );
        })
        .ok()
}

fn host_options(
    arguments: HostArguments,
    call_log_key: telemetry::CallLogKey,
    device_token: DeviceTokenSource,
) -> HostOptions {
    HostOptions {
        queue: arguments.queue,
        outbox: arguments.outbox,
        models: arguments.models,
        server: arguments.server,
        device_token,
        desktop_settings: arguments.desktop_settings,
        call_log_key,
        app_link: if arguments.stop_when_stdin_closes {
            AppLink::StdinPipe
        } else {
            AppLink::Detached
        },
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
