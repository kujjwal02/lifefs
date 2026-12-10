//! How a run ends: the event the host stores for it, and whether the host keeps serving after.

use std::path::Path;

use jiff::Timestamp;

use crate::call_job::{FailedRun, FinishedRun};
use crate::error::DesktopJobError;
use crate::failure::failure_event;
use crate::job::{DesktopJobEvent, DesktopJobId, JobFailure, OwnerAction, Unfinished};
use crate::queue::ClaimedJob;
use crate::server_failure::ServerFailure;
use crate::speaker_models::{SpeakerModels, SpeakerStep, SpeakerStepSkip};
use crate::step_record::{
    DIARIZATION_FILE_NAME, MANIFEST_FILE_NAME, RECEIPT_FILE_NAME, TRANSCRIPT_RECORD_FILE_NAME,
    has_record,
};

/// What the host does once a run's event is stored.
#[derive(Debug, Clone, Copy)]
pub(super) enum AfterRun {
    KeepServing,
    /// A finalize passed its limit and its mux still runs; only the process's end stops it.
    ExitForHungFinalize,
}

impl AfterRun {
    /// Returns while the host keeps serving; ends the process otherwise.
    pub(super) fn follow(self) {
        match self {
            Self::KeepServing => {}
            Self::ExitForHungFinalize => exit_for_hung_finalize(),
        }
    }
}

/// The event a run that returned gives, and whether the host keeps serving after it.
pub(super) fn ended_run(
    job: &ClaimedJob,
    run: Result<FinishedRun, FailedRun>,
) -> (DesktopJobEvent, AfterRun) {
    let after = after_run(&run);
    (finished_event(job, run), after)
}

fn after_run(run: &Result<FinishedRun, FailedRun>) -> AfterRun {
    let is_hung_finalize = matches!(
        run,
        Err(FailedRun {
            error: DesktopJobError::Finalize(call_finalize::FinalizeError::TimedOut),
            ..
        })
    );
    if is_hung_finalize {
        AfterRun::ExitForHungFinalize
    } else {
        AfterRun::KeepServing
    }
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
        // The transcribe step logged the wait.
        Err(FailedRun {
            error: DesktopJobError::CaptionsUnsettled,
            unfinished,
        }) => failure_event(
            &DesktopJobError::CaptionsUnsettled,
            Timestamp::now(),
            unfinished,
        ),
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
pub(super) fn waits_for_speech_set(job_id: DesktopJobId) -> DesktopJobEvent {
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
/// written the panic to the crash dump. A panic may have left the loaded diarise models
/// half-updated, so they are dropped; the next call that needs them loads them again.
pub(super) fn panicked_run(
    job: &ClaimedJob,
    speaker_models: &mut SpeakerModels,
    models: &Path,
) -> (DesktopJobEvent, AfterRun) {
    *speaker_models = SpeakerModels::new(models.to_owned());
    tracing::error!(
        job.id = job.job_id.as_i64(),
        error.kind = "step_panicked",
        "call media job panicked; it fails for good"
    );
    let event = DesktopJobEvent::RunFailedForGood {
        failure: JobFailure::Local,
        unfinished: unfinished_after_panic(&job.folder),
    };
    (event, AfterRun::KeepServing)
}

/// What a panicked run left to do, read from the records its steps left in the call folder, as
/// `run_call_job` decides it for a failed run. A skipped step leaves no record, as diarise does
/// with no models, so that run reads as `EarlierStep`: the job keeps its fragments and the
/// archive sweep leaves it, as for any earlier failure. A record that cannot be looked up counts
/// as missing, for the same reason.
fn unfinished_after_panic(folder: &Path) -> Unfinished {
    let has = |file_name| has_record(folder, file_name).unwrap_or(false);
    let is_archive_next =
        has(TRANSCRIPT_RECORD_FILE_NAME) && has(MANIFEST_FILE_NAME) && has(DIARIZATION_FILE_NAME);
    match (is_archive_next, has(RECEIPT_FILE_NAME)) {
        (false, _) => Unfinished::EarlierStep,
        (true, false) => Unfinished::ArchiveOnly,
        (true, true) => Unfinished::SpokenLanguageOnly,
    }
}

/// A finalize past its limit left a mux running that cannot be cancelled. The job's failure is
/// stored, so the host exits and the app starts a clean one.
fn exit_for_hung_finalize() -> ! {
    log_hung_finalize();
    std::process::exit(1);
}

fn log_hung_finalize() {
    tracing::error!(
        error.kind = "finalize_hung",
        "a finalize passed its limit; the job host exits"
    );
}

pub(super) fn log_failed_run(job_id: DesktopJobId, error: &DesktopJobError) {
    let server_failure = error.server_failure();
    tracing::warn!(
        job.id = job_id.as_i64(),
        error.kind = error.kind(),
        error.type = server_failure.map(ServerFailure::error_type),
        http.response.status_code = server_failure.and_then(ServerFailure::status_code),
        "call media job failed"
    );
}
