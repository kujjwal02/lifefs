//! The steps out of the settled states, `Done` and `Failed`: the events that queue a finished
//! or failed job again.

use crate::job::{ArchiveRun, DesktopJob, DesktopJobEvent, JobFailure, Unfinished};
use crate::speaker_models::{SpeakerStep, SpeakerStepSkip};

use super::MAX_ATTEMPTS;

/// A job the archive sweep queued has one run: a passing failure in it fails the job again,
/// and the next sweep queues it again. The 12 runs a new job may spend stay as they are.
const QUEUED_BY_SWEEP: DesktopJob = DesktopJob::Queued {
    attempts_done: MAX_ATTEMPTS - 1,
    interrupted_runs: 0,
};

const QUEUED_AGAIN: DesktopJob = DesktopJob::Queued {
    attempts_done: 0,
    interrupted_runs: 0,
};

pub(super) fn after_done(
    speakers: SpeakerStep,
    archive: ArchiveRun,
    event: DesktopJobEvent,
) -> Option<DesktopJob> {
    let skipped_for_models = match speakers {
        SpeakerStep::Skipped { reason } => reason.waits_for_models(),
        SpeakerStep::Diarized => false,
    };
    match event {
        // Every other step left its record, so the run that follows only diarises.
        DesktopJobEvent::SpeakerModelsInstalled if skipped_for_models => Some(QUEUED_AGAIN),
        DesktopJobEvent::SpeakerMediaGone if skipped_for_models => Some(DesktopJob::Done {
            speakers: SpeakerStep::Skipped {
                reason: SpeakerStepSkip::MediaGone,
            },
            archive,
        }),
        // Every other step left its record, so the run that follows only archives, and
        // diarises when that step waits for its models.
        DesktopJobEvent::DriveCopyReady => match archive {
            ArchiveRun::SkippedCopyOff => Some(QUEUED_AGAIN),
            ArchiveRun::Ran => None,
        },
        DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone
        | DesktopJobEvent::Claimed
        | DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::TranscribeHeldForCaptions { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::RequeueRequested
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::ModelInstalled
        | DesktopJobEvent::RowUnreadable
        | DesktopJobEvent::ArchiveSweepDue => None,
    }
}

pub(super) fn after_failed(
    failure: JobFailure,
    unfinished: Unfinished,
    event: DesktopJobEvent,
) -> Option<DesktopJob> {
    match event {
        DesktopJobEvent::ArchiveSweepDue => {
            is_swept(failure, unfinished).then_some(QUEUED_BY_SWEEP)
        }
        DesktopJobEvent::RequeueRequested => Some(QUEUED_AGAIN),
        // The consent a sign-in gave: the job runs again within minutes, not at the next sweep.
        DesktopJobEvent::DriveCopyReady => match failure {
            JobFailure::DriveNeedsConsent => Some(QUEUED_AGAIN),
            JobFailure::Refused
            | JobFailure::Local
            | JobFailure::ModelNotInstalled
            | JobFailure::RetriesSpent
            | JobFailure::ModelsUnreadable => None,
        },
        DesktopJobEvent::ModelInstalled => match failure {
            JobFailure::ModelNotInstalled => Some(QUEUED_AGAIN),
            JobFailure::Refused
            | JobFailure::Local
            | JobFailure::RetriesSpent
            | JobFailure::DriveNeedsConsent
            | JobFailure::ModelsUnreadable => None,
        },
        DesktopJobEvent::Claimed
        | DesktopJobEvent::HostRestarted
        | DesktopJobEvent::HostStopped
        | DesktopJobEvent::StepStarted { .. }
        | DesktopJobEvent::RunSucceeded { .. }
        | DesktopJobEvent::RunFailedPassing { .. }
        | DesktopJobEvent::RunFailedOverBudget { .. }
        | DesktopJobEvent::RunFailedAwaitingOwner { .. }
        | DesktopJobEvent::ArchiveHeldForLiveCall { .. }
        | DesktopJobEvent::TranscribeHeldForCaptions { .. }
        | DesktopJobEvent::RunFailedServerDown { .. }
        | DesktopJobEvent::RunFailedForGood { .. }
        | DesktopJobEvent::RetryDue
        | DesktopJobEvent::SpeakerModelsInstalled
        | DesktopJobEvent::SpeakerMediaGone
        | DesktopJobEvent::RowUnreadable => None,
    }
}

/// Whether the archive sweep queues a job that failed with `failure` again. A Drive that was
/// out of reach or full may be right an hour later. A missing Drive consent is the copy
/// check's: `DriveCopyReady` queues it once a sign-in gives consent. A local fault, such as a
/// stem that differs from its manifest, repeats on every run until the owner looks, so it
/// waits for the owner's requeue. A job fails with the spoken-language check unfinished only when
/// settling it as English could not be written, a fault of this Mac, so it waits for the owner's
/// requeue.
const fn is_swept(failure: JobFailure, unfinished: Unfinished) -> bool {
    match (failure, unfinished) {
        (JobFailure::RetriesSpent | JobFailure::Refused, Unfinished::ArchiveOnly) => true,
        (
            JobFailure::Local
            | JobFailure::ModelNotInstalled
            | JobFailure::ModelsUnreadable
            | JobFailure::DriveNeedsConsent,
            Unfinished::ArchiveOnly,
        )
        | (
            JobFailure::RetriesSpent
            | JobFailure::Refused
            | JobFailure::Local
            | JobFailure::ModelNotInstalled
            | JobFailure::ModelsUnreadable
            | JobFailure::DriveNeedsConsent,
            Unfinished::EarlierStep | Unfinished::SpokenLanguageOnly,
        ) => false,
    }
}
