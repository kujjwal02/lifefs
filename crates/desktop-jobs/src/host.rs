//! The job host loop: claims the oldest due job, runs it, stores the event its run gives. One job
//! at a time. While no job is due, it releases the video fragments of finalized calls
//! (`fragment_pass`), queues failed archives again, and queues the calls that waited for a Drive
//! copy once the server gives one (`archive_sweep`).
//!
//! An app quit is not a crash. The app holds the host's stdin open and closes it at quit; the
//! host then puts its running job back in the queue with `HostStopped`, which counts no
//! interrupted run, and exits. A host that dies leaves its job `Running`, and the next host's
//! `requeue_interrupted` counts it.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_device_token::DeviceTokenFile;
use lifefs_outbox::Outbox;

use crate::archive_sweep::ArchiveSweep;
use crate::call_job::{FailedRun, FinishedRun, JobContext, run_call_job};
use crate::drive_grant::{DriveGrantClient, GrantFailure};
use crate::engines::{
    LocalModel, deepgram_proxy, is_local_model_installed, is_local_model_stale, load_local_model,
};
use crate::error::DesktopJobError;
use crate::failure::failure_event;
use crate::fragment_pass::FragmentPass;
use crate::host_lock::HostLock;
use crate::job::{DesktopJobEvent, DesktopJobId, JobFailure, OwnerAction, Unfinished};
use crate::queue::{ClaimedJob, DesktopJobQueue};
use crate::speaker_models::{SpeakerModels, SpeakerStep, SpeakerStepSkip};

/// How long the host waits before it looks at an empty queue again.
const IDLE_POLL: Duration = Duration::from_secs(2);

/// What the host runs with.
pub struct HostOptions {
    /// The job queue's SQLite file.
    pub queue: PathBuf,
    /// The outbox's SQLite file.
    pub outbox: PathBuf,
    /// The folder the speech and diarise models are installed in.
    pub models: PathBuf,
    /// The lifefs server's base URL.
    pub server: String,
    /// The file that holds the device token. Read before each request.
    pub device_token_file: PathBuf,
    /// The desktop settings file the call language is read from. `None` takes English.
    pub desktop_settings: Option<PathBuf>,
    /// Gives each run's call its `call.id`.
    pub call_log_key: telemetry::CallLogKey,
    pub app_link: AppLink,
}

/// How the app tells the host to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppLink {
    /// The app holds stdin open and closes it at quit.
    StdinPipe,
    /// Run by hand: only a kill stops the host.
    Detached,
}

/// The job the host runs now, shared with the thread that waits for the app's quit.
#[derive(Debug, Clone, Copy)]
enum JobSlot {
    Idle,
    Running { job_id: DesktopJobId },
}

type SharedSlot = Arc<Mutex<JobSlot>>;

/// Runs the queue until the app quits or a queue write fails.
///
/// # Errors
///
/// Returns the error that stopped the host: the queue or outbox did not open, another host's
/// lock could not be waited for, or a queue write failed.
pub fn run_host(options: &HostOptions) -> Result<(), DesktopJobError> {
    // Before anything reads the queue: a second host must not requeue the first one's job.
    let _host_lock = HostLock::take(&options.queue)?;
    let queue = Arc::new(DesktopJobQueue::open(&options.queue)?);
    let outbox = Outbox::open(&options.outbox)?;
    let device_token = DeviceTokenFile::at(options.device_token_file.clone());
    let deepgram = deepgram_proxy(&options.server, device_token.clone())?;
    let drive_grants = DriveGrantClient::new(&options.server, device_token)?;
    let mut speaker_models = SpeakerModels::new(options.models.clone());
    let mut local_model = LocalModel::NotInstalled;
    let slot: SharedSlot = Arc::new(Mutex::new(JobSlot::Idle));
    let mut fragment_pass = FragmentPass::new();
    let mut archive_sweep = ArchiveSweep::new();
    queue.requeue_interrupted()?;
    match options.app_link {
        AppLink::StdinPipe => stop_when_stdin_closes(Arc::clone(&queue), Arc::clone(&slot))?,
        AppLink::Detached => {}
    }
    loop {
        let Some(job) = claim(&queue, &slot)? else {
            requeue_for_installed_models(&queue, options, &speaker_models)?;
            fragment_pass.run_if_due(&queue, &outbox);
            archive_sweep.run_if_due(&queue, &drive_grants)?;
            std::thread::sleep(IDLE_POLL);
            continue;
        };
        let _job_span = job_span(options, &job).entered();
        // With no model loaded, a models folder that does not read fails the job as a model
        // that does not load does.
        if let Err(error) = refresh_local_model(&mut local_model, &options.models) {
            log_failed_run(job.job_id, &error);
            finish(
                &queue,
                &slot,
                job.job_id,
                failure_event(&error, Timestamp::now(), Unfinished::EarlierStep),
            )?;
            continue;
        }
        let run_with = |parakeet, detector, speaker_models: &mut SpeakerModels| {
            let context = JobContext {
                parakeet,
                detector,
                deepgram: &deepgram,
                outbox: &outbox,
                drive_grants: &drive_grants,
                queue: &queue,
                desktop_settings: options.desktop_settings.as_deref(),
            };
            finished_event(&job, run_call_job(&job, &context, speaker_models))
        };
        // A panic in a step fails this one job for good; the host keeps serving the queue.
        let event = std::panic::catch_unwind(AssertUnwindSafe(|| match &local_model {
            LocalModel::NotInstalled => waits_for_speech_set(job.job_id),
            LocalModel::DetectorOnly(detector) => run_with(None, detector, &mut speaker_models),
            LocalModel::Loaded { parakeet, detector } => {
                run_with(Some(parakeet), detector, &mut speaker_models)
            }
        }))
        .unwrap_or_else(|_panic| panicked_run(job.job_id));
        finish(&queue, &slot, job.job_id, event)?;
        stop_after_hung_finalize();
    }
}

/// Loads the local model again when an install changed what `load_local_model` would load.
/// The old model is dropped first, so the host never holds two models at once. A loaded model
/// stays when the folder does not read: it still hears calls, and a job that only diarises must
/// not fail on a speech folder it does not need.
fn refresh_local_model(local_model: &mut LocalModel, models: &Path) -> Result<(), DesktopJobError> {
    let is_stale = match (is_local_model_stale(local_model, models), &*local_model) {
        (Ok(is_stale), _) => is_stale,
        (Err(error), LocalModel::DetectorOnly(_) | LocalModel::Loaded { .. }) => {
            log_loaded_model_kept(&error);
            false
        }
        (Err(error), LocalModel::NotInstalled) => return Err(error),
    };
    if is_stale {
        *local_model = LocalModel::NotInstalled;
        *local_model = load_local_model(models)?;
    }
    Ok(())
}

/// Queues again the jobs that waited for a model now on disk.
fn requeue_for_installed_models(
    queue: &DesktopJobQueue,
    options: &HostOptions,
    speaker_models: &SpeakerModels,
) -> Result<(), DesktopJobError> {
    // As for the speaker models below, an error requeues nothing and the next job meets it.
    if let Ok(true) = is_local_model_installed(&options.models) {
        queue.requeue_waiting_for_model()?;
    }
    // An unreadable models folder must not stop the host, so an error requeues nothing. The
    // diarize step of the next call meets the same error, skips and logs it, and the app shows
    // the skip; a log line here would repeat every idle poll.
    if let Ok(true) = speaker_models.are_on_disk() {
        queue.requeue_speakerless_done()?;
    }
    Ok(())
}

fn hold(slot: &Mutex<JobSlot>) -> MutexGuard<'_, JobSlot> {
    // The slot is one copied value; a panic cannot leave it half-written.
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Claims under the slot lock, so a quit never misses a job claimed in the same instant.
fn claim(
    queue: &DesktopJobQueue,
    slot: &Mutex<JobSlot>,
) -> Result<Option<ClaimedJob>, DesktopJobError> {
    let mut held = hold(slot);
    let claimed = queue.claim_due(Timestamp::now())?;
    if let Some(job) = &claimed {
        *held = JobSlot::Running { job_id: job.job_id };
    }
    Ok(claimed)
}

fn finish(
    queue: &DesktopJobQueue,
    slot: &Mutex<JobSlot>,
    job_id: DesktopJobId,
    event: DesktopJobEvent,
) -> Result<(), DesktopJobError> {
    let mut held = hold(slot);
    queue.apply(job_id, event)?;
    *held = JobSlot::Idle;
    Ok(())
}

/// Starts the thread that waits for the app to close stdin, then queues the running job again
/// and ends the process. It holds the slot lock to the end, so the job's own last write cannot
/// land after `HostStopped`.
fn stop_when_stdin_closes(
    queue: Arc<DesktopJobQueue>,
    slot: SharedSlot,
) -> Result<(), DesktopJobError> {
    std::thread::Builder::new()
        .name("app-quit-watch".to_owned())
        .spawn(move || {
            // A read error ends the wait the same as end of file: the app is gone either way.
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).ok();
            let held = hold(&slot);
            if let JobSlot::Running { job_id } = *held
                && let Err(error) = queue.apply(job_id, DesktopJobEvent::HostStopped)
            {
                log_stop_failed(job_id, &error);
            }
            log_app_quit();
            std::process::exit(0);
        })
        .map(drop)
        .map_err(DesktopJobError::QuitWatch)
}

/// Every log line of the run, the diarise and archive crates' included, carries the job and its
/// call.
fn job_span(options: &HostOptions, job: &ClaimedJob) -> tracing::Span {
    tracing::info_span!(
        "call_media_job",
        job.id = job.job_id.as_i64(),
        call.id = %options.call_log_key.log_id(job.call_key.as_str()),
    )
}

fn finished_event(job: &ClaimedJob, run: Result<FinishedRun, FailedRun>) -> DesktopJobEvent {
    match run {
        Ok(FinishedRun { speakers, archive }) => {
            match speakers {
                SpeakerStep::Diarized => log_job_done(job.job_id),
                SpeakerStep::Skipped {
                    reason:
                        SpeakerStepSkip::ModelsNotInstalled
                        | SpeakerStepSkip::MediaGone
                        | SpeakerStepSkip::ModelsUnreadable,
                } => log_diarize_skipped(job.job_id),
            }
            DesktopJobEvent::RunSucceeded { speakers, archive }
        }
        Err(FailedRun {
            error: DesktopJobError::LiveCallHold,
            unfinished,
        }) => {
            log_held_for_live_call(job.job_id);
            failure_event(&DesktopJobError::LiveCallHold, Timestamp::now(), unfinished)
        }
        Err(FailedRun { error, unfinished }) => {
            log_failed_run(job.job_id, &error);
            let event = failure_event(&error, Timestamp::now(), unfinished);
            if let DesktopJobEvent::RunFailedAwaitingOwner { action, .. } = event {
                log_awaiting_owner(job.job_id, action);
            }
            event
        }
    }
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_job_done(job_id: DesktopJobId) {
    tracing::info!(job.id = job_id.as_i64(), "call media job done");
}

fn log_diarize_skipped(job_id: DesktopJobId) {
    tracing::info!(
        job.id = job_id.as_i64(),
        "call media job done; diarise skipped"
    );
}

fn log_loaded_model_kept(error: &DesktopJobError) {
    tracing::warn!(
        error.kind = error.kind(),
        "the models folder did not read; the loaded speech model stays"
    );
}

fn log_held_for_live_call(job_id: DesktopJobId) {
    tracing::info!(
        job.id = job_id.as_i64(),
        "call media job waits for a live call to end before its archive"
    );
}

fn log_awaiting_owner(job_id: DesktopJobId, action: OwnerAction) {
    tracing::warn!(
        job.id = job_id.as_i64(),
        job.owner_action = action.as_str(),
        "call media job waits for the owner"
    );
}

/// A job with no voice detector on disk fails for good, and `requeue_for_installed_models`
/// queues it again once the speech set is installed. The log line says why the call has no
/// audio lines until then.
fn waits_for_speech_set(job_id: DesktopJobId) -> DesktopJobEvent {
    tracing::warn!(
        job.id = job_id.as_i64(),
        "call media job failed; the voice detector is not installed, so it waits for the speech set"
    );
    DesktopJobEvent::RunFailedForGood {
        failure: JobFailure::ModelNotInstalled,
        unfinished: Unfinished::EarlierStep,
    }
}

/// The panic's text stays out of the log: it can quote call content. The panic hook has already
/// written the panic to the crash dump.
fn panicked_run(job_id: DesktopJobId) -> DesktopJobEvent {
    tracing::error!(
        job.id = job_id.as_i64(),
        error.kind = "step_panicked",
        "call media job panicked; it fails for good"
    );
    DesktopJobEvent::RunFailedForGood {
        failure: JobFailure::Local,
        unfinished: Unfinished::EarlierStep,
    }
}

/// A finalize past its limit left a mux running that cannot be cancelled. The job's failure is
/// stored, so the host exits and the app starts a clean one.
fn stop_after_hung_finalize() {
    if call_finalize::has_hung_run() {
        log_hung_finalize();
        std::process::exit(1);
    }
}

fn log_hung_finalize() {
    tracing::error!(
        error.kind = "finalize_hung",
        "a finalize passed its limit; the job host exits"
    );
}

fn log_failed_run(job_id: DesktopJobId, error: &DesktopJobError) {
    let grant_failure = error.grant_failure();
    tracing::warn!(
        job.id = job_id.as_i64(),
        error.kind = error.kind(),
        error.type = grant_failure.map(GrantFailure::error_type),
        http.response.status_code = grant_failure.and_then(GrantFailure::status_code),
        "call media job failed"
    );
}

fn log_stop_failed(job_id: DesktopJobId, error: &DesktopJobError) {
    tracing::error!(
        job.id = job_id.as_i64(),
        error.kind = error.kind(),
        "could not queue the running job again at the app's quit"
    );
}

fn log_app_quit() {
    tracing::info!("the app closed the job host's stdin; stopping");
}
