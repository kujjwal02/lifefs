//! The call jobs of this Mac as each meeting's page shows them, and the owner's requeue.
//! The queue belongs to `lifefs-desktop-jobs`; this module maps its states to the webview's
//! types, so a new state in the crate fails this match and not the page. The step, the owner
//! action and the failure are the crate's own types. The text that tells the owner what to do
//! is here, once, for the job list and the notification.

use std::collections::BTreeSet;

use lifefs_capture_supervisor::call_start_of_folder;
use lifefs_desktop_jobs::{
    AnnouncedAlert, DesktopJob, DesktopJobQueue, JobFailure, JobStep, ListedJob, ListedState,
    OwnerAction, OwnerAlert, SpeakerStep, SpeakerStepSkip,
};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;

/// One call's job as the job list shows it.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct CallJob {
    pub call_key: String,
    /// The folder, which the requeue names.
    pub folder: String,
    pub started: CallStart,
    pub progress: CallJobProgress,
    /// UTC, RFC 3339. The webview shows it in the cached server zone.
    pub updated_at: String,
}

/// When the call started, from its folder name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallStart {
    /// UTC, RFC 3339. The webview shows it in the cached server zone.
    Known { at: String },
    /// The folder is named another way.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallJobProgress {
    Queued,
    Running {
        step: JobStep,
    },
    WaitingRetry,
    /// Only the owner clears the wait, by `action`. A requeue runs the job at once.
    /// `instruction` tells the owner what to do, in the words the notification uses.
    AwaitingOwner {
        action: OwnerAction,
        instruction: &'static str,
    },
    Done {
        speakers: CallJobSpeakers,
    },
    Failed {
        reason: JobFailure,
    },
    /// A newer build wrote the stored state. The host leaves the row as it is.
    Unreadable,
}

/// What a notification and the job list tell the owner about one alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerText {
    pub title: &'static str,
    pub instruction: &'static str,
}

/// The one text of each owner alert.
#[must_use]
pub const fn owner_alert_text(alert: OwnerAlert) -> OwnerText {
    match alert {
        OwnerAlert::Wait(action) => owner_text(action),
        OwnerAlert::SpeakerModelsUnreadable => OwnerText {
            title: "Speaker detection was skipped",
            instruction: "The speaker detection models could not be read, so a call has no speakers. Its transcript was sent. Install speaker detection again in Settings, Recording; the call then runs again.",
        },
        OwnerAlert::Failed(failure) => failure_text(failure),
    }
}

/// The one text of each failure. The archive sweep runs a job that failed in its archive step
/// again each hour; the watch announces a failure once per job, so a repeat stays quiet.
const fn failure_text(failure: JobFailure) -> OwnerText {
    match failure {
        JobFailure::Refused => OwnerText {
            title: "A call was refused",
            instruction: "The server, Deepgram or Google Drive refused a call's request. If only the Drive copy is left, lifefs tries again each hour. Otherwise open Setup and choose Try again.",
        },
        JobFailure::Local => OwnerText {
            title: "A call could not be read",
            instruction: "lifefs could not read a call's folder or its recording on this Mac. Check that the disk is connected and has free space, then choose Try again in Setup.",
        },
        JobFailure::ModelNotInstalled => OwnerText {
            title: "Install speech recognition",
            instruction: "A call waits for speech recognition. Install it in Settings, Recording; the call then runs again.",
        },
        JobFailure::RetriesSpent => OwnerText {
            title: "A call stopped after every retry",
            instruction: "The server, Deepgram or Google Drive stayed out of reach for over an hour. If only the Drive copy is left, lifefs tries again each hour. Otherwise open Setup and choose Try again.",
        },
        JobFailure::DriveNeedsConsent => OwnerText {
            title: "Google Drive needs your consent",
            instruction: "A call was not copied to Google Drive. Sign in to Google with Drive access in Settings, Accounts; lifefs copies the call within minutes.",
        },
        JobFailure::ModelsUnreadable => OwnerText {
            title: "The models folder could not be read",
            instruction: "Install the models again in Settings, Recording, then choose Try again in Setup.",
        },
    }
}

/// The one text of each owner action.
const fn owner_text(action: OwnerAction) -> OwnerText {
    match action {
        OwnerAction::PairDevice => OwnerText {
            title: "Pair this Mac to transcribe calls",
            instruction: "A call waits for the device token. Pair this Mac, then choose Try again.",
        },
        OwnerAction::SetServerKey => OwnerText {
            title: "Transcription waits for the server",
            instruction: "The server has no working Deepgram key. Set the key on the server, then choose Try again.",
        },
        OwnerAction::FixSettingsFile => OwnerText {
            title: "Transcription waits for the settings file",
            instruction: "The lifefs settings file does not read. Choose Try again to write it from the app's settings.",
        },
        OwnerAction::InstallMultilingualModel => OwnerText {
            title: "Install speech recognition",
            instruction: "This call's language needs the full speech recognition set. Install speech recognition in Settings, Recording, then choose Try again in Setup or on the meeting.",
        },
        OwnerAction::SetDeepgramProvider => OwnerText {
            title: "Transcription needs Deepgram",
            instruction: "This call has no captions, and its language is one this Mac cannot transcribe. Set transcription.provider to deepgram on the server, or pick another call language in Settings, Recording; then choose Try again.",
        },
        OwnerAction::RetryStopCut => OwnerText {
            title: "A call waits for its Stop",
            instruction: "lifefs could not remove what was recorded after you chose Stop, so the call is not transcribed or archived. Check that the disk has free space and the call folder can be written, then choose Try again.",
        },
    }
}

/// Whether a done job got its speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CallJobSpeakers {
    Diarized,
    /// The diarise models are not installed. The job runs again once they are.
    SkippedModelsNotInstalled,
    /// The models came after the stems were deleted. Nothing is left to diarise.
    SkippedMediaGone,
    /// The diarise models folder did not read. The job runs again once the models read.
    /// `instruction` tells the owner what to do, in the words the notification uses.
    SkippedModelsUnreadable {
        instruction: &'static str,
    },
}

/// Every call job on this Mac, oldest first.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn list_call_jobs(app: AppHandle) -> Result<Vec<CallJob>, CommandError> {
    let listed = listed_jobs(&app)
        .map_err(|error| CommandError::new(format!("The job list could not be read: {error}")))?;
    Ok(listed
        .into_iter()
        .map(|job| CallJob {
            call_key: job.call_key,
            started: job
                .folder
                .file_name()
                .and_then(|name| call_start_of_folder(&name.to_string_lossy()))
                .map_or(CallStart::Unknown, |at| CallStart::Known {
                    at: at.to_string(),
                }),
            folder: job.folder.display().to_string(),
            progress: progress_of(&job.state),
            updated_at: job.updated_at.to_string(),
        })
        .collect())
}

/// Queues the job of `folder` again when it failed or waits for a retry or the owner. Finished
/// steps are not repeated. A job that waits on the settings file gets the file written first,
/// from the settings this app holds, so the run that follows reads it.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn requeue_call_job(app: AppHandle, folder: String) -> Result<(), CommandError> {
    let folder = std::path::Path::new(&folder);
    let queue = open_queue(&app).map_err(|error| {
        CommandError::new(format!("The job queue could not be opened: {error}"))
    })?;
    let waits_on_settings = queue
        .list_jobs()
        .map_err(|error| CommandError::new(format!("The job list could not be read: {error}")))?
        .iter()
        .any(|job| {
            job.folder == folder
                && owner_alert_of(&job.state)
                    == Some(OwnerAlert::Wait(OwnerAction::FixSettingsFile))
        });
    if waits_on_settings {
        app.state::<DesktopState>()
            .change_settings(|_| {})
            .map_err(|error| {
                CommandError::new(format!("The settings file could not be written: {error}"))
            })?;
    }
    queue
        .requeue_failed(folder)
        .map_err(|error| CommandError::new(format!("The job could not be queued again: {error}")))
}

/// Every job in the queue, as the crate lists it.
///
/// # Errors
///
/// The queue error, when the queue file does not open or read.
pub fn listed_jobs(
    app: &AppHandle,
) -> Result<Vec<ListedJob>, lifefs_desktop_jobs::DesktopJobError> {
    open_queue(app)?.list_jobs()
}

/// The alerts announced before, kept in the queue file across app starts.
///
/// # Errors
///
/// The queue error, when the queue file does not open or read.
pub fn announced_alerts(
    app: &AppHandle,
) -> Result<BTreeSet<AnnouncedAlert>, lifefs_desktop_jobs::DesktopJobError> {
    open_queue(app)?.announced_owner_alerts()
}

/// Stores the announced alerts, so the next app start does not announce them again.
///
/// # Errors
///
/// The queue error, when the queue file does not open or write.
pub fn keep_announced_alerts(
    app: &AppHandle,
    alerts: &BTreeSet<AnnouncedAlert>,
) -> Result<(), lifefs_desktop_jobs::DesktopJobError> {
    open_queue(app)?.keep_announced_owner_alerts(alerts)
}

// SQLite opens the file in under a millisecond, so a command holds no queue of its own.
fn open_queue(app: &AppHandle) -> Result<DesktopJobQueue, lifefs_desktop_jobs::DesktopJobError> {
    DesktopJobQueue::open(&app.state::<DesktopState>().dirs().desktop_jobs())
}

/// The alert a job holds for the owner: the action it waits on, a skip they can fix, or its
/// failure.
#[must_use]
pub const fn owner_alert_of(listed: &ListedState) -> Option<OwnerAlert> {
    match progress_of(listed) {
        CallJobProgress::AwaitingOwner { action, .. } => Some(OwnerAlert::Wait(action)),
        CallJobProgress::Done {
            speakers: CallJobSpeakers::SkippedModelsUnreadable { .. },
        } => Some(OwnerAlert::SpeakerModelsUnreadable),
        CallJobProgress::Done {
            speakers:
                CallJobSpeakers::Diarized
                | CallJobSpeakers::SkippedModelsNotInstalled
                | CallJobSpeakers::SkippedMediaGone,
        }
        | CallJobProgress::Queued
        | CallJobProgress::Running { .. }
        | CallJobProgress::WaitingRetry
        | CallJobProgress::Unreadable => None,
        CallJobProgress::Failed { reason } => Some(OwnerAlert::Failed(reason)),
    }
}

const fn progress_of(listed: &ListedState) -> CallJobProgress {
    let ListedState::Readable(state) = listed else {
        return CallJobProgress::Unreadable;
    };
    match state {
        DesktopJob::Queued { .. } => CallJobProgress::Queued,
        DesktopJob::Running { step, .. } => CallJobProgress::Running { step: *step },
        DesktopJob::WaitingRetry { .. } => CallJobProgress::WaitingRetry,
        DesktopJob::AwaitingOwner { action, .. } => CallJobProgress::AwaitingOwner {
            action: *action,
            instruction: owner_text(*action).instruction,
        },
        DesktopJob::Done { speakers, .. } => CallJobProgress::Done {
            speakers: match speakers {
                SpeakerStep::Diarized => CallJobSpeakers::Diarized,
                SpeakerStep::Skipped {
                    reason: SpeakerStepSkip::ModelsNotInstalled,
                } => CallJobSpeakers::SkippedModelsNotInstalled,
                SpeakerStep::Skipped {
                    reason: SpeakerStepSkip::MediaGone,
                } => CallJobSpeakers::SkippedMediaGone,
                SpeakerStep::Skipped {
                    reason: SpeakerStepSkip::ModelsUnreadable,
                } => CallJobSpeakers::SkippedModelsUnreadable {
                    instruction: owner_alert_text(OwnerAlert::SpeakerModelsUnreadable).instruction,
                },
            },
        },
        DesktopJob::Failed { failure, .. } => CallJobProgress::Failed { reason: *failure },
    }
}
