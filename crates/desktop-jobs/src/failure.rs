//! Which queue event a failed run gives: retried soon, waiting for the owner, or failed for
//! good. The rule is decided per error variant, so a new variant cannot fall into a class
//! unseen.

use call_finalize::FinalizeError;
use jiff::Timestamp;
use lifefs_media_archive::{ArchiveError, DriveError};
use lifefs_stt::{FailureClass, OwnerFix};

use crate::call_job::FailedRun;
use crate::error::DesktopJobError;
use crate::job::{ClaimedRun, DesktopJobEvent, JobFailure, OwnerAction, Unfinished};
use crate::job_transitions::is_ended_by;
use crate::server_failure::ServerFailure;

/// The class of a failure, before it becomes an event with a time.
enum RunOutcome {
    /// It may pass by itself: the network, a busy lock, a server that is down.
    Passing,
    /// The server's budget for this device is spent for `retry_after_s`. It costs no attempt.
    OverBudget {
        retry_after_s: u64,
    },
    /// Only the owner clears it, by the action. It costs no attempt.
    AwaitingOwner(OwnerAction),
    /// The archive waits for a live call to end. It costs no attempt.
    LiveCall,
    /// The transcribe step waits for the call's captions to settle. It costs no attempt.
    CaptionsUnsettled,
    /// The lifefs server was out of reach or failed inside. It costs no attempt.
    ServerDown,
    ForGood(JobFailure),
}

/// The queue event for a run that ended with `error` at `at`, with `unfinished` left to do.
pub(crate) fn failure_event(
    error: &DesktopJobError,
    at: Timestamp,
    unfinished: Unfinished,
) -> DesktopJobEvent {
    match outcome_of(error) {
        RunOutcome::Passing => DesktopJobEvent::RunFailedPassing { at, unfinished },
        RunOutcome::OverBudget { retry_after_s } => {
            DesktopJobEvent::RunFailedOverBudget { at, retry_after_s }
        }
        RunOutcome::AwaitingOwner(action) => DesktopJobEvent::RunFailedAwaitingOwner { at, action },
        RunOutcome::LiveCall => DesktopJobEvent::ArchiveHeldForLiveCall { at },
        RunOutcome::CaptionsUnsettled => DesktopJobEvent::TranscribeHeldForCaptions { at },
        RunOutcome::ServerDown => DesktopJobEvent::RunFailedServerDown { at },
        RunOutcome::ForGood(failure) => DesktopJobEvent::RunFailedForGood {
            failure,
            unfinished,
        },
    }
}

/// Whether `error` fails the job for good, with no retry of its own.
pub(crate) fn is_for_good(error: &DesktopJobError) -> bool {
    matches!(outcome_of(error), RunOutcome::ForGood(_))
}

/// Whether a failure of the optional spoken-language check, met at `at` in `run`, settles the
/// check as English (decision 125). It does when it ends the job, as `step` decides from the
/// event this module gives the error: a failure for good, or a passing failure in the job's last
/// run. It does too when it waits for a server Deepgram key: the owner may run with none, and
/// the media purge must not wait for a key that never comes. Every other wait settles nothing:
/// `pair_device` holds every server step, the archive's too.
pub(crate) fn settles_language_check(
    error: &DesktopJobError,
    run: ClaimedRun,
    at: Timestamp,
) -> bool {
    let event = failure_event(error, at, Unfinished::SpokenLanguageOnly);
    // The owner may run with no Deepgram key, or with the provider `local`.
    let is_server_key_missing = matches!(
        event,
        DesktopJobEvent::RunFailedAwaitingOwner {
            action: OwnerAction::SetServerKey | OwnerAction::SetDeepgramProvider,
            ..
        }
    );
    is_server_key_missing || is_ended_by(run, event)
}

/// Whether `error` may pass by itself, with no owner and no change on this Mac.
pub(crate) fn may_pass(error: &DesktopJobError) -> bool {
    match outcome_of(error) {
        RunOutcome::Passing
        | RunOutcome::OverBudget { .. }
        | RunOutcome::LiveCall
        | RunOutcome::CaptionsUnsettled
        | RunOutcome::ServerDown => true,
        RunOutcome::AwaitingOwner(_) | RunOutcome::ForGood(_) => false,
    }
}

fn outcome_of(error: &DesktopJobError) -> RunOutcome {
    match error {
        DesktopJobError::Speech(speech_error) => speech_outcome(speech_error.class()),
        DesktopJobError::Finalize(finalize_error) => finalize_outcome(finalize_error),
        DesktopJobError::Archive(archive_error) => archive_outcome(archive_error),
        // Another process held the database lock longer than the busy timeout.
        DesktopJobError::Queue(_)
        | DesktopJobError::Outbox(_)
        // A stray entry in the calls folder must not fail every archive for good; the next run
        // probes again.
        | DesktopJobError::LiveCallProbe { .. } => RunOutcome::Passing,
        // As a cut that fails: no step reads the folder until the owner frees the disk.
        DesktopJobError::StopMarkNotHeld(_) => RunOutcome::AwaitingOwner(OwnerAction::RetryStopCut),
        DesktopJobError::DeviceToken { .. } | DesktopJobError::DeviceTokenRefused => {
            RunOutcome::AwaitingOwner(OwnerAction::PairDevice)
        }
        DesktopJobError::LiveCallHold => RunOutcome::LiveCall,
        DesktopJobError::CaptionsUnsettled => RunOutcome::CaptionsUnsettled,
        DesktopJobError::DriveGrant { failure } | DesktopJobError::CallCaptions { failure } => {
            server_outcome(*failure)
        }
        // A settings file that does not read is fixed in the app, not by a retry.
        DesktopJobError::Settings(_) => RunOutcome::AwaitingOwner(OwnerAction::FixSettingsFile),
        // The host queues the job again once the speech set is on disk.
        DesktopJobError::SpeechModelNotInstalled => {
            RunOutcome::ForGood(JobFailure::ModelNotInstalled)
        }
        DesktopJobError::LanguageNeedsLocalModel { .. } => {
            RunOutcome::AwaitingOwner(OwnerAction::InstallMultilingualModel)
        }
        DesktopJobError::LanguageNeedsDeepgram { .. } => {
            RunOutcome::AwaitingOwner(OwnerAction::SetDeepgramProvider)
        }
        // Only the owner's Google sign-in clears it; `requeue_failed` or the next archive sweep
        // then runs the archive.
        DesktopJobError::DriveNeedsConsent { .. } => {
            RunOutcome::ForGood(JobFailure::DriveNeedsConsent)
        }
        DesktopJobError::ModelFiles(_) => RunOutcome::ForGood(JobFailure::ModelsUnreadable),
        DesktopJobError::CreateFolder { .. }
        | DesktopJobError::UnreadableState { .. }
        | DesktopJobError::FolderNotUtf8 { .. }
        | DesktopJobError::FolderName(_)
        | DesktopJobError::InvalidStep(_)
        | DesktopJobError::Stems(_)
        | DesktopJobError::NoMedia { .. }
        | DesktopJobError::ReadFile { .. }
        | DesktopJobError::ReplyCache(_)
        // Only `lifefs-jobs history` meets it; a run never does.
        | DesktopJobError::UnknownJob { .. }
        | DesktopJobError::WriteFile { .. }
        | DesktopJobError::LoadModel { .. }
        | DesktopJobError::ClipPieceOutsideWindow { .. }
        | DesktopJobError::Diarize(_)
        | DesktopJobError::ArchiveRuntime(_)
        | DesktopJobError::LineJson(_)
        | DesktopJobError::ServerUrl { .. }
        | DesktopJobError::UnreadableRecord { .. }
        | DesktopJobError::ManifestMissing { .. }
        | DesktopJobError::LanguagePinMissing { .. }
        | DesktopJobError::StopMarkUnreadable { .. }
        // `call.mp4` and the `media_finalized` line hold the media from before the cut; only a
        // new mux could leave it out, and the sent line cannot change.
        | DesktopJobError::CutAfterFinalize
        | DesktopJobError::HostLock { .. }
        | DesktopJobError::QuitWatch(_) => RunOutcome::ForGood(JobFailure::Local),
    }
}

fn speech_outcome(class: FailureClass) -> RunOutcome {
    match class {
        FailureClass::Passing => RunOutcome::Passing,
        FailureClass::WaitFor { retry_after_s } => RunOutcome::OverBudget { retry_after_s },
        FailureClass::AwaitingOwner(OwnerFix::PairDevice) => {
            RunOutcome::AwaitingOwner(OwnerAction::PairDevice)
        }
        FailureClass::AwaitingOwner(OwnerFix::SetServerKey) => {
            RunOutcome::AwaitingOwner(OwnerAction::SetServerKey)
        }
        FailureClass::AwaitingOwner(OwnerFix::SetDeepgramProvider) => {
            RunOutcome::AwaitingOwner(OwnerAction::SetDeepgramProvider)
        }
        FailureClass::Refused => RunOutcome::ForGood(JobFailure::Refused),
        FailureClass::Local => RunOutcome::ForGood(JobFailure::Local),
    }
}

/// A down server fails every call it ends on, so its wait spends no retry. Another status or an
/// unreadable grant may be this build's fault, so it spends the retries.
const fn server_outcome(failure: ServerFailure) -> RunOutcome {
    if failure.is_server_down() {
        RunOutcome::ServerDown
    } else {
        RunOutcome::Passing
    }
}

fn finalize_outcome(error: &FinalizeError) -> RunOutcome {
    match error {
        // Another finalize run or a capture that is still closing holds the folder for now.
        FinalizeError::Busy | FinalizeError::Recording => RunOutcome::Passing,
        // Media from after a user Stop must not leave the Mac, so no step runs until the cut
        // does, and the owner hears of it.
        FinalizeError::StemCut(_) | FinalizeError::VideoCut(_) => {
            RunOutcome::AwaitingOwner(OwnerAction::RetryStopCut)
        }
        FinalizeError::Io { .. }
        | FinalizeError::Audio(_)
        | FinalizeError::Video(_)
        | FinalizeError::Mp4Write { .. }
        | FinalizeError::PartRead { .. }
        | FinalizeError::Record { .. }
        | FinalizeError::CleanMic { .. }
        | FinalizeError::Unsupported
        | FinalizeError::NoMedia
        | FinalizeError::MediaPath(_)
        | FinalizeError::TimedOut => RunOutcome::ForGood(JobFailure::Local),
    }
}

fn archive_outcome(error: &ArchiveError) -> RunOutcome {
    match error {
        ArchiveError::Drive(DriveError::SignInAgain) => {
            RunOutcome::ForGood(JobFailure::DriveNeedsConsent)
        }
        // The upload starts where the last run stopped; an expired token is replaced next run.
        ArchiveError::Drive(DriveError::Network { .. } | DriveError::AccessTokenExpired) => {
            RunOutcome::Passing
        }
        // A restore or erase of the same folder holds `archive.lock`; it ends soon.
        ArchiveError::Busy => RunOutcome::Passing,
        // A full Drive, a missing or trashed folder, an invalid id or hash from Drive, or Drive's
        // refusal: a retry meets the same.
        ArchiveError::Drive(
            DriveError::QuotaExceeded
            | DriveError::NotFound { .. }
            | DriveError::Trashed
            | DriveError::RangeNotSatisfiable { .. }
            | DriveError::MalformedReply { .. }
            | DriveError::Other { .. },
        ) => RunOutcome::ForGood(JobFailure::Refused),
        // A checksum that does not match repeats on every run: the local file or Drive's copy
        // changed, and the owner must look.
        ArchiveError::LocalFile { .. }
        | ArchiveError::PathOutsideFolder
        | ArchiveError::LocalMismatch { .. }
        | ArchiveError::VerificationFailed { .. }
        | ArchiveError::LocalFileDiffers { .. }
        | ArchiveError::NoCallMedia
        | ArchiveError::ReceiptIncomplete
        | ArchiveError::NotACallFolder
        | ArchiveError::HolderUnknown => RunOutcome::ForGood(JobFailure::Local),
    }
}

/// What the later steps gave once the transcribe step is done, or the run's failure when it is
/// not. A captions wait spends no attempt, so a later step's failure that needs the owner or
/// ends the job outranks it: behind the wait it would rerun every 2 min with no attempt spent.
/// The transcribe step stays unfinished either way, so the next run takes it again.
#[expect(
    clippy::type_complexity,
    reason = "the step results pass through unchanged once the transcribe step is done"
)]
pub(crate) fn transcribed_first<Archive, Speakers>(
    transcribed: Result<u32, DesktopJobError>,
    archived: Result<Result<Archive, DesktopJobError>, DesktopJobError>,
    diarized: Result<Speakers, DesktopJobError>,
) -> Result<
    (
        u32,
        Result<Result<Archive, DesktopJobError>, DesktopJobError>,
        Result<Speakers, DesktopJobError>,
    ),
    FailedRun,
> {
    match transcribed {
        Ok(window_count) => Ok((window_count, archived, diarized)),
        Err(DesktopJobError::CaptionsUnsettled) => Err(captions_wait_or_later(archived, diarized)),
        Err(error) => Err(FailedRun::from(error)),
    }
}

fn captions_wait_or_later<Archive, Speakers>(
    archived: Result<Result<Archive, DesktopJobError>, DesktopJobError>,
    diarized: Result<Speakers, DesktopJobError>,
) -> FailedRun {
    let archive_error = match archived {
        Err(error) | Ok(Err(error)) => Some(error),
        Ok(Ok(_)) => None,
    };
    let error = [archive_error, diarized.err()]
        .into_iter()
        .flatten()
        .find(|later| !may_pass(later))
        .unwrap_or(DesktopJobError::CaptionsUnsettled);
    FailedRun::from(error)
}
