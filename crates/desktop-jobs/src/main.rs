//! `lifefs-jobs`: the desktop job host. The app spawns it and restarts it when it exits. It runs
//! the queue's jobs one at a time, oldest first.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use jiff::Timestamp;
use lifefs_desktop_jobs::{
    ClaimedJob, DesktopJobError, DesktopJobEvent, DesktopJobQueue, JobFailure, LocalModel,
    deepgram_proxy, is_local_model_installed, load_local_model, run_call_media,
};
use lifefs_outbox::Outbox;
use lifefs_stt::{DeepgramProxy, FailureClass, SttError};
use lifefs_stt_local::Parakeet;

/// How long the host waits before it looks at an empty queue again.
const IDLE_POLL: Duration = Duration::from_secs(2);

#[derive(Parser)]
#[command(name = "lifefs-jobs", about = "Runs the desktop job queue")]
struct Arguments {
    /// The job queue's SQLite file.
    #[arg(long)]
    queue: PathBuf,
    /// The outbox's SQLite file.
    #[arg(long)]
    outbox: PathBuf,
    /// The folder the speech model is installed in.
    #[arg(long)]
    models: PathBuf,
    /// The lifefs server's base URL.
    #[arg(long)]
    server: String,
    /// A file that holds the device token.
    #[arg(long)]
    device_token_file: PathBuf,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    match host(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(exception.message = %error, "the job host stopped");
            eprintln!("lifefs-jobs: {error}");
            ExitCode::FAILURE
        }
    }
}

fn host(arguments: &Arguments) -> Result<(), DesktopJobError> {
    let queue = DesktopJobQueue::open(&arguments.queue)?;
    let outbox = Outbox::open(&arguments.outbox)?;
    let mut deepgram = deepgram_proxy(&arguments.server, &arguments.device_token_file)?;
    let mut local_model = LocalModel::NotInstalled;
    queue.requeue_interrupted()?;
    loop {
        let Some(job) = queue.claim_due(Timestamp::now())? else {
            if is_local_model_installed(&arguments.models) {
                queue.requeue_waiting_for_model()?;
            }
            std::thread::sleep(IDLE_POLL);
            continue;
        };
        if let LocalModel::NotInstalled = local_model {
            match load_local_model(&arguments.models) {
                Ok(loaded) => local_model = loaded,
                Err(error) => {
                    tracing::warn!(exception.message = %error, "the speech model did not load");
                    queue.apply(job.job_id, failure_event(&error))?;
                    continue;
                }
            }
        }
        let event = match &local_model {
            LocalModel::NotInstalled => DesktopJobEvent::RunFailedForGood {
                failure: JobFailure::ModelNotInstalled,
            },
            LocalModel::Loaded(parakeet) => {
                run_event(&job, parakeet, &mut deepgram, &outbox, arguments)
            }
        };
        queue.apply(job.job_id, event)?;
    }
}

fn run_event(
    job: &ClaimedJob,
    parakeet: &Parakeet,
    deepgram: &mut DeepgramProxy,
    outbox: &Outbox,
    arguments: &Arguments,
) -> DesktopJobEvent {
    let first_run = run_call_media(job, parakeet, deepgram, outbox);
    let last_run = match first_run {
        // The device was paired again while the host ran: the token file holds a new token.
        // Saved replies answer the windows the first run did.
        Err(DesktopJobError::Speech(SttError::KeyRefused { status: 401, .. })) => {
            match deepgram_proxy(&arguments.server, &arguments.device_token_file) {
                Ok(proxy_with_fresh_token) => {
                    *deepgram = proxy_with_fresh_token;
                    run_call_media(job, parakeet, deepgram, outbox)
                }
                Err(error) => Err(error),
            }
        }
        Ok(_) | Err(_) => first_run,
    };
    match last_run {
        Ok(_window_count) => {
            tracing::info!("call media job done");
            DesktopJobEvent::RunSucceeded
        }
        Err(error) => {
            tracing::warn!(exception.message = %error, "call media job failed");
            failure_event(&error)
        }
    }
}

/// Whether the job is tried again after `error`.
fn failure_event(error: &DesktopJobError) -> DesktopJobEvent {
    let passing = DesktopJobEvent::RunFailedPassing {
        at: Timestamp::now(),
    };
    let local = DesktopJobEvent::RunFailedForGood {
        failure: JobFailure::Local,
    };
    match error {
        DesktopJobError::Speech(SttError::ProviderKeyNotSet { .. }) => {
            DesktopJobEvent::RunFailedAwaitingServerKey {
                at: Timestamp::now(),
            }
        }
        DesktopJobError::Speech(speech_error) => match speech_error.class() {
            FailureClass::Passing => passing,
            FailureClass::Refused => DesktopJobEvent::RunFailedForGood {
                failure: JobFailure::Refused,
            },
            FailureClass::Local => local,
        },
        // Another process held the database lock longer than the busy timeout.
        DesktopJobError::Queue(_) | DesktopJobError::Outbox(_) => passing,
        DesktopJobError::CreateFolder { .. }
        | DesktopJobError::UnreadableState { .. }
        | DesktopJobError::FolderNotUtf8 { .. }
        | DesktopJobError::InvalidStep(_)
        | DesktopJobError::Stems(_)
        | DesktopJobError::NoAudio { .. }
        | DesktopJobError::ReadFile { .. }
        | DesktopJobError::WriteFile { .. }
        | DesktopJobError::LoadModel { .. }
        | DesktopJobError::LineJson(_)
        | DesktopJobError::ServerUrl { .. } => local,
    }
}
