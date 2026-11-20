//! The call jobs of this Mac as the Settings Speech pane shows them, and the owner's requeue.
//! The queue belongs to `lifefs-desktop-jobs`; this module maps its states to the webview's
//! types, so a new state in the crate fails this match and not the page.

use lifefs_desktop_jobs::{
    DesktopJob, DesktopJobQueue, JobFailure, JobStep, ListedJob, ListedState, OwnerAction,
    SpeakerStep, SpeakerStepSkip,
};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;

/// One call's job as the job list shows it.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct CallJob {
    pub call_key: String,
    pub folder: String,
    pub progress: CallJobProgress,
    /// UTC, RFC 3339. The webview shows it in IST.
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallJobProgress {
    Queued,
    Running {
        step: CallJobStep,
    },
    WaitingRetry,
    /// Only the owner clears the wait, by `action`. A requeue runs the job at once.
    AwaitingOwner {
        action: CallJobOwnerAction,
    },
    Done {
        speakers: CallJobSpeakers,
    },
    Failed {
        reason: CallJobFailure,
    },
    /// A newer build wrote the stored state. The host leaves the row as it is.
    Unreadable,
}

/// What the owner does so a waiting job can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CallJobOwnerAction {
    PairDevice,
    SetServerKey,
    FixSettingsFile,
    InstallMultilingualModel,
}

/// The step a running job is at. `window` counts from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum CallJobStep {
    Repair,
    Transcribe { window: u32, windows: u32 },
    Finalize,
    Diarize,
    Archive,
}

/// Whether a done job got its speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CallJobSpeakers {
    Diarized,
    /// The diarise models are not installed. The job runs again once they are.
    SkippedModelsNotInstalled,
    /// The models came after the stems were deleted. Nothing is left to diarise.
    SkippedMediaGone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CallJobFailure {
    Refused,
    Local,
    ModelNotInstalled,
    RetriesSpent,
    /// The owner signs in to Google with Drive access, then requeues.
    DriveNeedsConsent,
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
            folder: job.folder.display().to_string(),
            progress: progress_of(&job.state),
            updated_at: job.updated_at,
        })
        .collect())
}

/// Queues the job of `folder` again when it failed or waits for a retry or the owner. Finished
/// steps are not repeated.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn requeue_call_job(app: AppHandle, folder: String) -> Result<(), CommandError> {
    open_queue(&app)
        .map_err(|error| CommandError::new(format!("The job queue could not be opened: {error}")))?
        .requeue_failed(std::path::Path::new(&folder))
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

// SQLite opens the file in under a millisecond, so a command holds no queue of its own.
fn open_queue(app: &AppHandle) -> Result<DesktopJobQueue, lifefs_desktop_jobs::DesktopJobError> {
    DesktopJobQueue::open(&app.state::<DesktopState>().dirs().desktop_jobs())
}

/// The action a job waits on, or `None` when it waits on nobody.
#[must_use]
pub const fn owner_action_of(listed: &ListedState) -> Option<CallJobOwnerAction> {
    match progress_of(listed) {
        CallJobProgress::AwaitingOwner { action } => Some(action),
        CallJobProgress::Queued
        | CallJobProgress::Running { .. }
        | CallJobProgress::WaitingRetry
        | CallJobProgress::Done { .. }
        | CallJobProgress::Failed { .. }
        | CallJobProgress::Unreadable => None,
    }
}

const fn progress_of(listed: &ListedState) -> CallJobProgress {
    let ListedState::Readable(state) = listed else {
        return CallJobProgress::Unreadable;
    };
    match state {
        DesktopJob::Queued { .. } => CallJobProgress::Queued,
        DesktopJob::Running { step, .. } => CallJobProgress::Running {
            step: step_of(*step),
        },
        DesktopJob::WaitingRetry { .. } => CallJobProgress::WaitingRetry,
        DesktopJob::AwaitingOwner { action, .. } => CallJobProgress::AwaitingOwner {
            action: match action {
                OwnerAction::PairDevice => CallJobOwnerAction::PairDevice,
                OwnerAction::SetServerKey => CallJobOwnerAction::SetServerKey,
                OwnerAction::FixSettingsFile => CallJobOwnerAction::FixSettingsFile,
                OwnerAction::InstallMultilingualModel => {
                    CallJobOwnerAction::InstallMultilingualModel
                }
            },
        },
        DesktopJob::Done { speakers } => CallJobProgress::Done {
            speakers: match speakers {
                SpeakerStep::Diarized => CallJobSpeakers::Diarized,
                SpeakerStep::Skipped {
                    reason: SpeakerStepSkip::ModelsNotInstalled,
                } => CallJobSpeakers::SkippedModelsNotInstalled,
                SpeakerStep::Skipped {
                    reason: SpeakerStepSkip::MediaGone,
                } => CallJobSpeakers::SkippedMediaGone,
            },
        },
        DesktopJob::Failed { failure } => CallJobProgress::Failed {
            reason: match failure {
                JobFailure::Refused => CallJobFailure::Refused,
                JobFailure::Local => CallJobFailure::Local,
                JobFailure::ModelNotInstalled => CallJobFailure::ModelNotInstalled,
                JobFailure::RetriesSpent => CallJobFailure::RetriesSpent,
                JobFailure::DriveNeedsConsent => CallJobFailure::DriveNeedsConsent,
            },
        },
    }
}

const fn step_of(step: JobStep) -> CallJobStep {
    match step {
        JobStep::Repair => CallJobStep::Repair,
        JobStep::Transcribe { window, windows } => CallJobStep::Transcribe { window, windows },
        JobStep::Finalize => CallJobStep::Finalize,
        JobStep::Diarize => CallJobStep::Diarize,
        JobStep::Archive => CallJobStep::Archive,
    }
}
