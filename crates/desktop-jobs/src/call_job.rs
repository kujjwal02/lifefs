//! One call folder's job: repair, the clean mic stem, speech-to-text for a call without captions
//! (decision 151), finalize, diarise, the archive when it is on, then the spoken-language check
//! when the transcribe step left it pending; a check whose failure would end the job settles
//! English, and the job is done. The archive waits while a capture records a call on this Mac,
//! so an upload never competes with a live call for the uplink. The transcribe step waits while
//! the call may still get captions; the steps after it still run.
//!
//! Each step leaves a record in the call folder (`transcript-record.json`,
//! `media-manifest.json`, `diarization.json`, `archive-receipt.json`) and the outbox keeps one
//! row per line id. A job that runs again, after a kill or a failure, repeats no finished step
//! and writes no line twice.
//!
//! The job first waits up to `AUDIO_SETTLE_WAIT` for the capture to close its last segment. The
//! repair runs before anything reads the stems: it rewrites `audio.json` and the WAV headers
//! a dead writer left open, and every line id holds the capture's end time. A run that starts
//! over then reads the same end time and writes the same ids.
//!
//! The clean mic step (`call_finalize::clean_mic_stems`) cancels the far end's echo in each mic
//! stem and suppresses its noise, into a derived `NNN-mic.clean.wav` that speech-to-text and the
//! mix read. Both need it, so a failed clean step stops both; diarisation reads the remote stem
//! alone and still runs.
//!
//! Speech-to-text runs before the mux and a failed step does not stop the steps that do not need
//! its output: a call whose mux fails still gets its transcript and its speakers, and a finalized
//! call is archived whatever the transcript or the speakers did. Each failed step is logged with
//! its kind. The job then ends with the first failure, so the queue's retry rule and
//! `requeue_failed` run the rest later. A job that fails for good in the archive step alone is
//! queued again by the host's hourly archive sweep (`archive_sweep`).

use std::path::Path;
use std::time::Duration;

use call_finalize::HeldFolder;
use jiff::Timestamp;
use lifefs_core::MediaManifest;
use lifefs_outbox::Outbox;
use lifefs_stt::DeepgramProxy;
use lifefs_stt_local::{Parakeet, SpeechDetector};

use crate::archive_step::archive_finalized_call;
use crate::call_captions::CallCaptionsClient;
use crate::diarize_step::diarize_call;
use crate::drive_grant::DriveGrantClient;
use crate::error::DesktopJobError;
use crate::failure::{is_for_good, settles_language_check, transcribed_first};
use crate::finalize_step::{finalize_call, report_finalize_failed};
use crate::job::{ArchiveRun, DesktopJobEvent, DesktopJobId, JobStep, Unfinished};
use crate::queue::{ClaimedJob, DesktopJobQueue};
use crate::server_failure::ServerFailure;
use crate::speaker_models::{SpeakerModels, SpeakerStep};
use crate::stems::{CaptureSpan, capture_span};
use crate::transcribe::{
    CallEngines, LanguageCheck, check_spoken_language_again, language_check, settle_as_english,
    transcribe_call,
};

/// How long a job waits for the audio writer to close the call's last segment. The call ends a
/// moment before the capture process stops, so a job claimed at the end would otherwise find the
/// folder still recording and wait for its next try.
const AUDIO_SETTLE_WAIT: Duration = Duration::from_secs(60);

/// What a job runs with: the host's engines and stores.
pub(crate) struct JobContext<'host> {
    /// `None` when only the voice detector is installed.
    pub parakeet: Option<&'host Parakeet>,
    pub detector: &'host SpeechDetector,
    pub deepgram: &'host DeepgramProxy,
    pub captions: &'host CallCaptionsClient,
    pub outbox: &'host Outbox,
    pub drive_grants: &'host DriveGrantClient,
    pub queue: &'host DesktopJobQueue,
    /// The desktop settings file the call language is read from.
    pub desktop_settings: Option<&'host Path>,
}

/// Writes the running job's step to its queue row, for the app's job list.
pub(crate) struct JobProgress<'host> {
    queue: &'host DesktopJobQueue,
    job_id: DesktopJobId,
}

impl JobProgress<'_> {
    /// # Errors
    ///
    /// Returns the database error, or `InvalidStep` when the app stopped the host meanwhile.
    pub(crate) fn started(&self, step: JobStep) -> Result<(), DesktopJobError> {
        log_step(self.job_id, step);
        self.queue
            .apply(self.job_id, DesktopJobEvent::StepStarted { step })
            .map(drop)
    }
}

/// What a run that succeeded did in its optional steps.
pub(crate) struct FinishedRun {
    pub speakers: SpeakerStep,
    pub archive: ArchiveRun,
}

/// A run's failure, and what the job has left to do after it.
pub(crate) struct FailedRun {
    pub error: DesktopJobError,
    pub unfinished: Unfinished,
}

/// A failure before the archive step, or before any step.
impl From<DesktopJobError> for FailedRun {
    fn from(error: DesktopJobError) -> Self {
        Self {
            error,
            unfinished: Unfinished::EarlierStep,
        }
    }
}

/// Runs every step of the job and returns what the diarise and archive steps did: a Mac with
/// no diarise models skips that step, the archive does nothing while the Drive copy is off, and
/// the job is done either way.
///
/// # Errors
///
/// Returns `Finalize(Recording)` or `Finalize(Busy)` before any line is written, while a capture
/// or a Stop's cut holds the folder, and `StopMarkNotHeld` or `Finalize(StemCut)` while a user
/// Stop is not cut. Otherwise the first failure in step order, after
/// every step that could run has run. `Speech` carries the provider's failure, which decides
/// whether the job is tried again. A failure of the archive step is returned only when every
/// earlier step succeeded, and says so, which lets the archive sweep queue the job again. A
/// failure of the spoken-language check, which runs last, says so too; the sweep leaves it. A
/// check failure that would end the job settles the call as English instead, and the run
/// succeeds.
pub(crate) fn run_call_job(
    job: &ClaimedJob,
    context: &JobContext<'_>,
    speaker_models: &mut SpeakerModels,
) -> Result<FinishedRun, FailedRun> {
    let progress = JobProgress {
        queue: context.queue,
        job_id: job.job_id,
    };
    // Before the hold, so a user Stop's cut can run during the wait.
    wait_for_audio(&job.folder)?;
    // Held to the end of the run, so a user Stop's cut never shortens a file a step reads. A cut
    // that finds it held runs at the next `ready_to_read`.
    let held = call_finalize::hold_folder(&job.folder).map_err(DesktopJobError::from)?;
    let ready_to_read = || ready_to_read(job, context.queue, &held);
    // `claim_due` stored the repair step, so no `StepStarted` is written for it.
    ready_to_read()?;
    // Every later line's id holds the capture's end time, so a folder with nothing placed on
    // the wall clock has no line to write.
    let capture = capture_span(&job.folder)?;
    let engines = CallEngines {
        parakeet: context.parakeet,
        detector: context.detector,
        deepgram: context.deepgram,
        captions: context.captions,
        desktop_settings: context.desktop_settings,
    };
    let transcribed = clean_and_transcribe(job, context, &held, &progress, &engines, &capture);
    let finalized = progress
        .started(JobStep::Finalize)
        .and_then(|()| ready_to_read())
        .and_then(|()| {
            let finalized = finalize_call(job, &held, context.outbox, capture.ended_at);
            if let Err(error) = &finalized
                && is_for_good(error)
            {
                // The run still fails with the finalize error; a lost line only hides the stems.
                let reported = report_finalize_failed(job, context.outbox, capture.ended_at);
                log_failed_step(job.job_id, JobStep::Finalize.as_str(), &reported);
            }
            finalized
        });
    log_failed_step(job.job_id, JobStep::Finalize.as_str(), &finalized);
    let diarized = progress
        .started(JobStep::Diarize)
        .and_then(|()| ready_to_read())
        .and_then(|()| diarize_call(job, speaker_models, context.outbox, &capture));
    log_failed_step(job.job_id, JobStep::Diarize.as_str(), &diarized);
    // A call that did not finalize has no manifest to archive; it keeps the finalize failure.
    let archived = finalized.map(|manifest| {
        let archived = archive_finalized(job, context, &held, &progress, &manifest, &capture);
        log_failed_step(job.job_id, JobStep::Archive.as_str(), &archived);
        archived
    });
    // Last, so no earlier step waits on Deepgram.
    let rechecked = spoken_language_if_pending(job, context, &held, &progress, &engines, &capture);
    let (window_count, archived, diarized) = transcribed_first(transcribed, archived, diarized)?;
    let archived = archived?;
    let speaker_step = diarized?;
    let archive = archived.map_err(|error| FailedRun {
        error,
        unfinished: Unfinished::ArchiveOnly,
    })?;
    settled_check(job, context.outbox, &capture, rechecked).map_err(|error| FailedRun {
        error,
        unfinished: Unfinished::SpokenLanguageOnly,
    })?;
    log_window_count(job.job_id, window_count);
    Ok(FinishedRun {
        speakers: speaker_step,
        archive,
    })
}

/// The clean mic step, then the transcribe step, which hears the clean mic stem and so waits
/// for it. Returns the call's window count.
fn clean_and_transcribe(
    job: &ClaimedJob,
    context: &JobContext<'_>,
    held: &HeldFolder,
    progress: &JobProgress<'_>,
    engines: &CallEngines<'_>,
    capture: &CaptureSpan,
) -> Result<u32, DesktopJobError> {
    let cleaned = progress
        .started(JobStep::CleanMic)
        .and_then(|()| ready_to_read(job, context.queue, held))
        .and_then(|()| call_finalize::clean_mic_stems(held).map_err(DesktopJobError::from));
    log_failed_step(job.job_id, JobStep::CleanMic.as_str(), &cleaned);
    cleaned?;
    let transcribed = transcribe_call(job, engines, context.outbox, capture, progress);
    log_failed_step(job.job_id, "transcribe", &transcribed);
    transcribed
}

/// The archive step of a finalized call. It needs the manifest alone, so a call with no
/// speakers is still archived.
fn archive_finalized(
    job: &ClaimedJob,
    context: &JobContext<'_>,
    held: &HeldFolder,
    progress: &JobProgress<'_>,
    manifest: &MediaManifest,
    capture: &CaptureSpan,
) -> Result<ArchiveRun, DesktopJobError> {
    progress.started(JobStep::Archive)?;
    ready_to_read(job, context.queue, held)?;
    archive_finalized_call(
        job,
        held,
        manifest,
        context.drive_grants,
        context.outbox,
        capture,
    )
}

/// Where the `SpokenLanguage` step failed: before the check, in the record read, the step start
/// or the folder repair, or in the check itself.
enum LanguageStepFailure {
    BeforeCheck(DesktopJobError),
    Check(DesktopJobError),
}

/// The `SpokenLanguage` step of a call whose transcribe step left the check pending.
fn spoken_language_if_pending(
    job: &ClaimedJob,
    context: &JobContext<'_>,
    held: &HeldFolder,
    progress: &JobProgress<'_>,
    engines: &CallEngines<'_>,
    capture: &CaptureSpan,
) -> Result<(), LanguageStepFailure> {
    let ready = language_check(&job.folder).and_then(|check| match check {
        LanguageCheck::Settled => Ok(LanguageCheck::Settled),
        LanguageCheck::Pending => progress
            .started(JobStep::SpokenLanguage)
            .and_then(|()| ready_to_read(job, context.queue, held))
            .map(|()| LanguageCheck::Pending),
    });
    log_failed_step(job.job_id, JobStep::SpokenLanguage.as_str(), &ready);
    match ready.map_err(LanguageStepFailure::BeforeCheck)? {
        LanguageCheck::Settled => return Ok(()),
        LanguageCheck::Pending => {}
    }
    let checked = check_spoken_language_again(job, engines, context.outbox, capture);
    log_failed_step(job.job_id, JobStep::SpokenLanguage.as_str(), &checked);
    checked.map_err(LanguageStepFailure::Check)
}

/// The spoken-language step's outcome. The check is optional: a failure of the check itself
/// that ends the job, or that waits for a server Deepgram key, settles English, and the job is
/// done (decision 125). Any other failure, the check's or one before it, is the run's.
fn settled_check(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture: &CaptureSpan,
    rechecked: Result<(), LanguageStepFailure>,
) -> Result<(), DesktopJobError> {
    match rechecked {
        Ok(()) => Ok(()),
        Err(LanguageStepFailure::Check(error))
            if settles_language_check(&error, job.run, Timestamp::now()) =>
        {
            settle_as_english(job, outbox, capture, &error)
        }
        Err(LanguageStepFailure::Check(error) | LanguageStepFailure::BeforeCheck(error)) => {
            Err(error)
        }
    }
}

/// Waits up to `AUDIO_SETTLE_WAIT` for the audio writer to let go of `folder`. The lock is
/// dropped at once: a rejoin's writer may need the folder, and the repair takes it again. A
/// writer still holding it after the wait makes the repair report `Recording`.
fn wait_for_audio(folder: &Path) -> Result<(), DesktopJobError> {
    stem_writer::FolderLock::take_within(folder, stem_writer::LOCK_FILE_NAME, AUDIO_SETTLE_WAIT)
        .map(drop)
        .map_err(|source| {
            DesktopJobError::from(call_finalize::FinalizeError::Io {
                path: folder.join(stem_writer::LOCK_FILE_NAME),
                source,
            })
        })
}

/// Moves the Stops and resumes the app kept in the queue into the folder, then repairs it and
/// runs every cut it holds. Each step runs it before it reads the folder.
fn ready_to_read(
    job: &ClaimedJob,
    queue: &DesktopJobQueue,
    held: &HeldFolder,
) -> Result<(), DesktopJobError> {
    queue.settle_stop_marks(&job.folder)?;
    call_finalize::repair_call_folder(held)?;
    Ok(())
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_step(job_id: DesktopJobId, step: JobStep) {
    tracing::debug!(
        job.id = job_id.as_i64(),
        job.step = step.as_str(),
        "a job step started"
    );
}

fn log_failed_step<Output>(
    job_id: DesktopJobId,
    step: &'static str,
    outcome: &Result<Output, DesktopJobError>,
) {
    // A hold is no failure. The host logs a live-call hold once for the run, and the transcribe
    // step logs a captions wait once at each look.
    if let Err(error) = outcome
        && !matches!(
            error,
            DesktopJobError::LiveCallHold | DesktopJobError::CaptionsUnsettled
        )
    {
        let server_failure = error.server_failure();
        tracing::warn!(
            job.id = job_id.as_i64(),
            job.step = step,
            error.kind = error.kind(),
            error.type = server_failure.map(ServerFailure::error_type),
            http.response.status_code = server_failure.and_then(ServerFailure::status_code),
            "a job step failed"
        );
    }
}

fn log_window_count(job_id: DesktopJobId, window_count: u32) {
    tracing::info!(
        job.id = job_id.as_i64(),
        job.window_count = window_count,
        "call transcribed"
    );
}
