//! `lifefs-jobs`: the desktop job host. The app spawns it and restarts it when it exits. It runs
//! the queue's jobs one at a time, oldest first.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use jiff::Timestamp;
use lifefs_desktop_jobs::{
    ClaimedJob, DesktopJobError, DesktopJobEvent, DesktopJobQueue, DriveGrantClient, JobFailure,
    LocalModel, SpeakerModels, SpeakerStep, SpeakerStepSkip, deepgram_proxy,
    is_local_model_installed, load_local_model, run_call_job,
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
    match host(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(exception.message = %error, "the job host stopped");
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
    let _file_level = match log_dir {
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

fn host(arguments: &Arguments) -> Result<(), DesktopJobError> {
    let queue = DesktopJobQueue::open(&arguments.queue)?;
    let outbox = Outbox::open(&arguments.outbox)?;
    let mut deepgram = deepgram_proxy(&arguments.server, &arguments.device_token_file)?;
    let drive_grants = DriveGrantClient::new(&arguments.server, &arguments.device_token_file)?;
    let mut local_model = LocalModel::NotInstalled;
    let mut speaker_models = SpeakerModels::new(arguments.models.clone());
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
                let stores = JobStores {
                    queue: &queue,
                    outbox: &outbox,
                    drive_grants: &drive_grants,
                };
                let speaker_models = &mut speaker_models;
                run_event(
                    &job,
                    parakeet,
                    &mut deepgram,
                    &stores,
                    speaker_models,
                    arguments,
                )
            }
        };
        queue.apply(job.job_id, event)?;
    }
}

/// Where a job's steps write, and where the archive step asks for its Drive token.
struct JobStores<'host> {
    queue: &'host DesktopJobQueue,
    outbox: &'host Outbox,
    drive_grants: &'host DriveGrantClient,
}

fn run_event(
    job: &ClaimedJob,
    parakeet: &Parakeet,
    deepgram: &mut DeepgramProxy,
    stores: &JobStores<'_>,
    speaker_models: &mut SpeakerModels,
    arguments: &Arguments,
) -> DesktopJobEvent {
    let (queue, outbox, drive_grants) = (stores.queue, stores.outbox, stores.drive_grants);
    let first_run = run_call_job(
        job,
        parakeet,
        deepgram,
        outbox,
        speaker_models,
        drive_grants,
        queue,
    );
    let last_run = match first_run {
        // The device was paired again while the host ran: the token file holds a new token.
        // Saved replies answer the windows the first run did.
        Err(DesktopJobError::Speech(SttError::KeyRefused { status: 401, .. })) => {
            match deepgram_proxy(&arguments.server, &arguments.device_token_file) {
                Ok(proxy_with_fresh_token) => {
                    *deepgram = proxy_with_fresh_token;
                    run_call_job(
                        job,
                        parakeet,
                        deepgram,
                        outbox,
                        speaker_models,
                        drive_grants,
                        queue,
                    )
                }
                Err(error) => Err(error),
            }
        }
        Ok(_) | Err(_) => first_run,
    };
    finished_event(last_run)
}

fn finished_event(last_run: Result<SpeakerStep, DesktopJobError>) -> DesktopJobEvent {
    match last_run {
        Ok(speaker_step) => {
            log_done_run(speaker_step);
            DesktopJobEvent::RunSucceeded
        }
        Err(error) => {
            log_failed_run(&error);
            failure_event(&error)
        }
    }
}

fn log_done_run(speaker_step: SpeakerStep) {
    match speaker_step {
        SpeakerStep::Diarized => log_job_done(),
        SpeakerStep::Skipped {
            reason: SpeakerStepSkip::ModelsNotInstalled,
        } => log_diarize_skipped(),
    }
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_job_done() {
    tracing::info!("call media job done");
}

fn log_diarize_skipped() {
    tracing::info!("call media job done; diarise skipped, its models are not installed");
}

fn log_failed_run(error: &DesktopJobError) {
    tracing::warn!(exception.message = %error, "call media job failed");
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
        DesktopJobError::Queue(_)
        | DesktopJobError::Outbox(_)
        // Another finalize run or a capture that is still closing holds the folder for now.
        | DesktopJobError::Finalize(
            call_finalize::FinalizeError::Busy | call_finalize::FinalizeError::Recording,
        )
        // Drive is a network service, and the upload starts where the last run stopped.
        | DesktopJobError::Archive(_)
        // The server is down or the device was paired again; the next run asks again.
        | DesktopJobError::DriveGrant { .. } => passing,
        // Only the owner's Google sign-in clears it; `requeue_failed` then runs the archive.
        DesktopJobError::DriveNeedsConsent { .. } => DesktopJobEvent::RunFailedForGood {
            failure: JobFailure::Refused,
        },
        DesktopJobError::Finalize(
            call_finalize::FinalizeError::Io { .. }
            | call_finalize::FinalizeError::Audio(_)
            | call_finalize::FinalizeError::Video(_)
            | call_finalize::FinalizeError::Mp4Write { .. }
            | call_finalize::FinalizeError::PartRead { .. }
            | call_finalize::FinalizeError::Record { .. }
            | call_finalize::FinalizeError::Unsupported
            | call_finalize::FinalizeError::NoMedia,
        )
        | DesktopJobError::CreateFolder { .. }
        | DesktopJobError::UnreadableState { .. }
        | DesktopJobError::FolderNotUtf8 { .. }
        | DesktopJobError::FolderName(_)
        | DesktopJobError::InvalidStep(_)
        | DesktopJobError::Stems(_)
        | DesktopJobError::NoAudio { .. }
        | DesktopJobError::ReadFile { .. }
        | DesktopJobError::WriteFile { .. }
        | DesktopJobError::LoadModel { .. }
        | DesktopJobError::Diarize(_)
        | DesktopJobError::TooManySpeakers { .. }
        | DesktopJobError::ArchiveRuntime(_)
        | DesktopJobError::LineJson(_)
        | DesktopJobError::ServerUrl { .. } => local,
    }
}
