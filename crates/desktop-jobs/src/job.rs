//! The lifecycle of one desktop job. `lifefs_core::job` models leases, input revisions and
//! pipeline deploys of a multi-worker server queue; one host process on one SQLite file has none
//! of those, so the desktop job is this smaller enum. `job_transitions::step` moves it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::speaker_models::SpeakerStep;

/// The queue row id of a desktop job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DesktopJobId(i64);

impl DesktopJobId {
    /// The row id, for the `job.id` log field and the app's own records.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }
}

impl std::str::FromStr for DesktopJobId {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl std::fmt::Display for DesktopJobId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl rusqlite::types::FromSql for DesktopJobId {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        i64::column_result(value).map(Self)
    }
}

impl rusqlite::ToSql for DesktopJobId {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        self.0.to_sql()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DesktopJob {
    /// Due now. `attempts_done` counts the runs that ended in a passing failure, so a run the
    /// host lost does not reset the retry count. `interrupted_runs` counts the runs that died
    /// with their host. A row written before either count existed reads as 0.
    Queued {
        #[serde(default)]
        attempts_done: u32,
        #[serde(default)]
        interrupted_runs: u32,
    },
    /// The host runs it, at `step`. A host that died left it here; the next host queues it
    /// again, or fails it on the third time.
    Running {
        attempt: u32,
        #[serde(default)]
        interrupted_runs: u32,
        #[serde(default)]
        step: JobStep,
    },
    /// A failure that may pass, such as no network, after run `attempt`. Due again at
    /// `due_at`.
    WaitingRetry {
        attempt: u32,
        #[serde(default)]
        interrupted_runs: u32,
        due_at: Timestamp,
    },
    /// A failure only the owner clears, by `action`. It spends no attempt. Due again at
    /// `due_at`, in case the owner fixed it outside the app; a requeue runs it at once.
    AwaitingOwner {
        action: OwnerAction,
        attempts_done: u32,
        interrupted_runs: u32,
        due_at: Timestamp,
    },
    /// Every line is in the outbox. `speakers` says whether the diarise step ran, `archive`
    /// whether the archive step sent a copy to Drive.
    Done {
        #[serde(default = "legacy_speakers")]
        speakers: SpeakerStep,
        #[serde(default)]
        archive: ArchiveRun,
    },
    /// A failure that a retry repeats, or the last of the passing failures a job may spend.
    /// `unfinished` says whether the archive sweep queues the job again.
    Failed {
        failure: JobFailure,
        #[serde(default)]
        unfinished: Unfinished,
    },
}

/// What a failed job has left to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unfinished {
    /// A step before the archive failed, or no step ran. A row written before the field
    /// existed reads as this.
    #[default]
    EarlierStep,
    /// Every step before the archive left its record and the archive failed, so a run that
    /// follows only archives.
    ArchiveOnly,
    /// Every step through the archive left its record and the spoken-language check, which
    /// runs last, is not settled. A check whose own failure ends the job settles English
    /// instead (decision 125), so a job fails here only when that settling could not be
    /// written, or when the step's start or folder repair failed. A run that follows only checks
    /// again.
    SpokenLanguageOnly,
}

/// The counts of the `Running` state a claim gave, which `job_transitions` reads to tell what a
/// failure of this run does to the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClaimedRun {
    pub(crate) attempt: u32,
    pub(crate) interrupted_runs: u32,
}

/// What the archive step of a done job did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRun {
    /// The step ran with the Drive copy on, so Drive holds the call. A row written before the
    /// field existed reads as this: hosts of that time kept no skip, so such a call waits for
    /// the owner's requeue.
    #[default]
    Ran,
    /// The Drive copy was off, so nothing was sent. The job runs again once the server gives a
    /// Drive token (`DriveCopyReady`).
    SkippedCopyOff,
}

/// A `Done` row written before the field existed reads as diarised. Hosts of that time wrote no
/// transcript record, so a rerun would hear the whole call again; a call they left without
/// speakers stays so.
const fn legacy_speakers() -> SpeakerStep {
    SpeakerStep::Diarized
}

/// The step a running job is at, for the app's job list. `window` counts from 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "name", rename_all = "snake_case")]
// The webview names it so; JSON carries no enum name, so the stored rows read the same.
#[serde(rename = "CallJobStep")]
pub enum JobStep {
    /// Repairs what a dead capture left open. A row written before steps existed reads as this.
    #[default]
    Repair,
    /// Cancels the far end's echo in each mic stem and suppresses its noise, into the clean
    /// mic stem that speech-to-text and the mix read.
    CleanMic,
    /// Speech-to-text of `window` (from 0) out of `windows`.
    Transcribe {
        window: u32,
        windows: u32,
    },
    Finalize,
    Diarize,
    Archive,
    /// The spoken-language check again, after its request failed in the transcribe step, and
    /// Deepgram in `multi` for each window it finds not English (decision 120).
    SpokenLanguage,
}

impl JobStep {
    /// The step's name, for the `job.step` log field.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Repair => "repair",
            Self::CleanMic => "clean_mic",
            Self::Transcribe { .. } => "transcribe",
            Self::Finalize => "finalize",
            Self::Diarize => "diarize",
            Self::Archive => "archive",
            Self::SpokenLanguage => "spoken_language",
        }
    }
}

/// What the owner does so a job waiting on them can run.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "snake_case")]
// The webview names it so; JSON carries no enum name, so the stored rows read the same.
#[serde(rename = "CallJobOwnerAction")]
pub enum OwnerAction {
    /// The device token is missing, exposed, unreadable or refused by the server.
    PairDevice,
    /// The server holds no Deepgram key, or Deepgram refused it.
    SetServerKey,
    /// The desktop settings file does not read.
    FixSettingsFile,
    /// The call language needs Parakeet v3 on this Mac: Deepgram does not take it, or the job
    /// pinned the Mac route and the installed model no longer covers the language. The host
    /// loads the new model before its next job.
    InstallMultilingualModel,
    /// The call language is one Parakeet does not cover, and the server's
    /// `transcription.provider` is `local`, so no engine may hear a call without captions. The
    /// owner sets the provider to `deepgram`, or picks a language Parakeet covers.
    SetDeepgramProvider,
    /// A user Stop's cut did not end the call's media. Nothing is sent or archived until it does.
    RetryStopCut,
}

impl OwnerAction {
    /// The action's name, for the `job.owner_action` log field.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PairDevice => "pair_device",
            Self::SetServerKey => "set_server_key",
            Self::FixSettingsFile => "fix_settings_file",
            Self::InstallMultilingualModel => "install_multilingual_model",
            Self::SetDeepgramProvider => "set_deepgram_provider",
            Self::RetryStopCut => "retry_stop_cut",
        }
    }
}

/// Why a job failed for good.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "snake_case")]
// The webview names it so; JSON carries no enum name, so the stored rows read the same.
#[serde(rename = "CallJobFailure")]
pub enum JobFailure {
    /// The provider refused the account or the request, or Drive refused the files.
    Refused,
    /// The call folder, its stems or a reply could not be read, or the run died with its host
    /// three times.
    Local,
    /// The speech model is not installed. The job is queued again once it is.
    ModelNotInstalled,
    /// Every one of `MAX_ATTEMPTS` runs met a failure that may pass, such as a server that is
    /// down.
    RetriesSpent,
    /// The archive is on and the owner has not given Drive access. The owner signs in to Google
    /// with Drive access, then requeues the job.
    DriveNeedsConsent,
    /// The speech models folder or this build's model catalogue did not read. The owner
    /// installs the models again in Settings, then requeues the job.
    ModelsUnreadable,
}

impl JobFailure {
    /// The failure's name, as the job state stores it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::Local => "local",
            Self::ModelNotInstalled => "model_not_installed",
            Self::RetriesSpent => "retries_spent",
            Self::DriveNeedsConsent => "drive_needs_consent",
            Self::ModelsUnreadable => "models_unreadable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopJobEvent {
    /// The host took the job.
    Claimed,
    /// A host started and found the job running under a host that is gone.
    HostRestarted,
    /// The app stopped the host while it ran the job, as at a quit. The run counts as neither
    /// an attempt nor an interrupted run.
    HostStopped,
    /// The running job moved on to `step`.
    StepStarted { step: JobStep },
    /// Every step ran; `speakers` says what the diarise step did, `archive` what the archive
    /// step did.
    RunSucceeded {
        speakers: SpeakerStep,
        archive: ArchiveRun,
    },
    /// The run failed in a way that may pass.
    RunFailedPassing {
        at: Timestamp,
        unfinished: Unfinished,
    },
    /// The server's budget for this device is spent until `retry_after_s` from `at`. The run
    /// spends no attempt: the request was not at fault.
    RunFailedOverBudget { at: Timestamp, retry_after_s: u64 },
    /// Only the owner clears the failure, by `action`. The job waits and spends no attempt.
    RunFailedAwaitingOwner { at: Timestamp, action: OwnerAction },
    /// Every step but the archive ran, and a call records on this Mac now. The job waits and
    /// spends no attempt.
    ArchiveHeldForLiveCall { at: Timestamp },
    /// The call may still get caption lines, so the transcribe step cannot tell whether it runs
    /// (decision 151). The job waits and spends no attempt.
    TranscribeHeldForCaptions { at: Timestamp },
    /// The lifefs server was out of reach or failed inside. The job waits and spends no attempt:
    /// the same request works once the server is back.
    RunFailedServerDown { at: Timestamp },
    RunFailedForGood {
        failure: JobFailure,
        unfinished: Unfinished,
    },
    /// The user asked for a failed or waiting job to run now.
    RequeueRequested,
    /// The retry wait is over.
    RetryDue,
    /// The speech model is now complete on disk.
    ModelInstalled,
    /// The diarise models are now on disk.
    SpeakerModelsInstalled,
    /// The diarise models are on disk, and the call's stems are gone, as after a purge.
    SpeakerMediaGone,
    /// The job's row holds a call key that is not a call key, so no run can start.
    RowUnreadable,
    /// The host's hourly archive sweep reached the job.
    ArchiveSweepDue,
    /// The server gave a Drive token for a new upload: the Drive copy is on and its keeper is
    /// signed in with Drive access.
    DriveCopyReady,
}

impl DesktopJobEvent {
    /// The event's name, for the transitions table.
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::HostRestarted => "host_restarted",
            Self::HostStopped => "host_stopped",
            Self::StepStarted { .. } => "step_started",
            Self::RunSucceeded { .. } => "run_succeeded",
            Self::RunFailedPassing { .. } => "run_failed_passing",
            Self::RunFailedOverBudget { .. } => "run_failed_over_budget",
            Self::RunFailedAwaitingOwner { .. } => "run_failed_awaiting_owner",
            Self::ArchiveHeldForLiveCall { .. } => "archive_held_for_live_call",
            Self::TranscribeHeldForCaptions { .. } => "transcribe_held_for_captions",
            Self::RunFailedServerDown { .. } => "run_failed_server_down",
            Self::RunFailedForGood { .. } => "run_failed_for_good",
            Self::RequeueRequested => "requeue_requested",
            Self::RetryDue => "retry_due",
            Self::ModelInstalled => "model_installed",
            Self::SpeakerModelsInstalled => "speaker_models_installed",
            Self::SpeakerMediaGone => "speaker_media_gone",
            Self::RowUnreadable => "row_unreadable",
            Self::ArchiveSweepDue => "archive_sweep_due",
            Self::DriveCopyReady => "drive_copy_ready",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a desktop job in {from:?} cannot take {event:?}")]
pub struct InvalidJobStep {
    pub from: DesktopJob,
    pub event: DesktopJobEvent,
}
