use std::path::PathBuf;

use crate::job::{DesktopJobId, InvalidJobStep};

#[derive(Debug, thiserror::Error)]
pub enum DesktopJobError {
    #[error("the job queue database failed: {0}")]
    Queue(#[from] rusqlite::Error),
    #[error("could not create the folder {path}: {source}")]
    CreateFolder {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the job row {job_id} holds a state this build cannot read: {source}")]
    UnreadableState {
        job_id: DesktopJobId,
        source: serde_json::Error,
    },
    #[error("the call folder has no usable name: {0}")]
    FolderName(#[from] lifefs_core::CallFolderNameError),
    #[error("the call folder path is not UTF-8: {path}")]
    FolderNotUtf8 { path: PathBuf },
    #[error(transparent)]
    InvalidStep(#[from] InvalidJobStep),
    #[error("could not read the call's stems: {0}")]
    Stems(#[from] stem_writer::StemWriterError),
    #[error("the call folder {folder} holds no stamped stem and no placed video")]
    NoMedia { folder: PathBuf },
    #[error("could not read {path}: {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    WriteFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("speech-to-text failed: {0}")]
    Speech(#[from] lifefs_stt::SttError),
    /// The clip plan came from the call's own windows, so a piece outside them is a code fault.
    #[error("the spoken-language clip plan names a piece outside window {window}")]
    ClipPieceOutsideWindow { window: u32 },
    #[error("the local speech model could not be loaded: {detail}")]
    LoadModel { detail: String },
    /// The call's route needs Parakeet, and only the voice detector is installed.
    #[error("the call needs a Parakeet speech model, and none is installed")]
    SpeechModelNotInstalled,
    /// Its text holds the call folder's path, so only the kind is logged.
    #[error("the saved speech-to-text replies failed: {0}")]
    ReplyCache(#[from] lifefs_stt::ReplyCacheError),
    #[error("the outbox refused a line: {0}")]
    Outbox(#[from] lifefs_outbox::OutboxError),
    #[error("could not write a line as JSON: {0}")]
    LineJson(#[source] serde_json::Error),
    #[error("could not finalize the call's media: {0}")]
    Finalize(#[from] call_finalize::FinalizeError),
    #[error("could not diarise the call: {0}")]
    Diarize(#[from] lifefs_diarize::DiarizeError),
    /// The speech models folder did not read, or this build's catalogue is broken. Distinct
    /// from a model that is not installed, which waits for the install. The diarise step skips
    /// on its own unreadable folder and only logs the `InstallError`.
    #[error("could not read the model files: {0}")]
    ModelFiles(#[source] lifefs_stt_local::InstallError),
    #[error("could not archive the call's media: {0}")]
    Archive(#[from] lifefs_media_archive::ArchiveError),
    /// The server gave no Drive token: it was out of reach, failed, or sent no grant.
    #[error("could not get a Drive token from the server: {failure}")]
    DriveGrant {
        failure: crate::server_failure::ServerFailure,
    },
    /// The server gave no answer to whether the call has captions: it was out of reach,
    /// failed, or sent a reply this build cannot read.
    #[error("could not ask the server whether the call has captions: {failure}")]
    CallCaptions {
        failure: crate::server_failure::ServerFailure,
    },
    /// The call may still get caption lines, so the transcribe step cannot yet tell whether it
    /// runs (decision 151). Not a fault: the job asks again.
    #[error("the call's captions are not settled yet")]
    CaptionsUnsettled,
    /// A user Stop or resume kept in the queue could not be written to the call folder. No step
    /// may read the folder until it is.
    #[error("could not write a kept user Stop or resume to the call folder: {0}")]
    StopMarkNotHeld(#[source] stem_writer::StemWriterError),
    #[error("a kept user Stop or resume does not read: {text}")]
    StopMarkUnreadable { text: String },
    /// A user Stop's cut changed the media after `call.mp4` was written, so `call.mp4` may hold
    /// media from after the Stop. It is not uploaded.
    #[error("a user Stop's cut ran after call.mp4 was written, so it is not archived")]
    CutAfterFinalize,
    /// The archive setting is on and the owner has not given Drive access.
    #[error("the archive needs a Google sign-in with Drive access: {reason}")]
    DriveNeedsConsent {
        reason: crate::drive_grant::DriveConsentProblem,
    },
    #[error("could not start the archive's async runtime: {0}")]
    ArchiveRuntime(#[source] std::io::Error),
    #[error("the server URL {raw:?} is not a URL: {source}")]
    ServerUrl {
        raw: String,
        source: url::ParseError,
    },
    /// The device token file the Drive grant request needs is not usable. The app writes it
    /// at pairing.
    #[error("the device token is not usable: {problem}")]
    DeviceToken {
        problem: lifefs_device_token::DeviceTokenProblem,
    },
    /// The server refused the device token for the Drive grant: the device was unpaired.
    #[error("the server refused the device token")]
    DeviceTokenRefused,
    /// A step record exists and does not read as this build's record. Running the step again
    /// could mux or upload twice, so the job stops for the owner.
    #[error("the step record {path} is unreadable: {detail}")]
    UnreadableRecord { path: PathBuf, detail: String },
    /// The archive receipt exists and the finalize manifest does not, so the folder lost a file
    /// a finished run wrote. A new mux would give `call.mp4` hashes the receipt does not hold.
    #[error("the call folder {folder} holds an archive receipt and no media manifest")]
    ManifestMissing { folder: PathBuf },
    /// The transcript record leaves the spoken-language check pending and the folder holds no
    /// language pin, though the transcribe step writes the pin first.
    #[error(
        "the call folder {folder} leaves the spoken-language check pending with no language pin"
    )]
    LanguagePinMissing { folder: PathBuf },
    /// The queue's host lock file could not be opened or locked.
    #[error("could not take the job host lock {path}: {source}")]
    HostLock {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The call language needs Parakeet v3 on this Mac, and the loaded model does not cover it.
    #[error("the call language {language} needs the multilingual Parakeet model on this Mac")]
    LanguageNeedsLocalModel { language: &'static str },
    /// The call language is one Parakeet does not cover, and `transcription.provider` is
    /// `local`, so no engine may hear the call (decision 151).
    #[error("the call language {language} needs transcription.provider set to deepgram")]
    LanguageNeedsDeepgram { language: &'static str },
    #[error("could not start the thread that waits for the app's quit: {0}")]
    QuitWatch(#[source] std::io::Error),
    #[error("could not read the desktop settings: {0}")]
    Settings(#[from] lifefs_settings::SettingsError),
    /// A capture records a call on this Mac now, so the archive waits for its end.
    #[error("a call records now; the archive waits for it to end")]
    LiveCallHold,
    /// The calls folder or a lock file in it did not read, so whether a call records is unknown.
    #[error("could not tell whether a call records, at {path}: {source}")]
    LiveCallProbe {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the queue holds no job {job_id}")]
    UnknownJob { job_id: DesktopJobId },
}

impl DesktopJobError {
    /// A closed name of the failure for the `error.kind` log field. The message itself holds
    /// paths, the macOS user name and provider text, so it never reaches the log.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Queue(_) => "queue",
            Self::CreateFolder { .. } => "create_folder",
            Self::UnreadableState { .. } => "unreadable_state",
            Self::FolderName(_) => "folder_name",
            Self::FolderNotUtf8 { .. } => "folder_not_utf8",
            Self::InvalidStep(_) => "invalid_step",
            Self::Stems(_) => "stems",
            Self::NoMedia { .. } => "no_media",
            Self::ReadFile { .. } => "read_file",
            Self::WriteFile { .. } => "write_file",
            Self::Speech(error) => error.kind(),
            Self::ClipPieceOutsideWindow { .. } => "clip_piece_outside_window",
            Self::LoadModel { .. } => "load_model",
            Self::SpeechModelNotInstalled => "speech_model_not_installed",
            Self::ReplyCache(error) => match error {
                lifefs_stt::ReplyCacheError::ReadFile { .. } => "reply_cache.read_file",
                lifefs_stt::ReplyCacheError::WriteFile { .. } => "reply_cache.write_file",
                lifefs_stt::ReplyCacheError::Encode(_) => "reply_cache.encode",
            },
            Self::Outbox(_) => "outbox",
            Self::LineJson(_) => "line_json",
            Self::Finalize(error) => finalize_kind(error),
            Self::Diarize(_) => "diarize",
            Self::ModelFiles(error) => error.kind(),
            Self::Archive(error) => error.log_fields().error_kind,
            Self::DriveGrant { .. } => "drive_grant",
            Self::CallCaptions { .. } => "call_captions",
            Self::CaptionsUnsettled => "captions_unsettled",
            Self::StopMarkNotHeld(_) => "stop_mark_not_held",
            Self::StopMarkUnreadable { .. } => "stop_mark_unreadable",
            Self::CutAfterFinalize => "cut_after_finalize",
            Self::DriveNeedsConsent { .. } => "drive_needs_consent",
            Self::ArchiveRuntime(_) => "archive_runtime",
            Self::ServerUrl { .. } => "server_url",
            Self::DeviceToken { .. } => "drive_grant_device_token",
            Self::DeviceTokenRefused => "drive_grant_device_token_refused",
            Self::UnreadableRecord { .. } => "unreadable_record",
            Self::ManifestMissing { .. } => "manifest_missing",
            Self::LanguagePinMissing { .. } => "language_pin_missing",
            Self::HostLock { .. } => "host_lock",
            Self::LanguageNeedsLocalModel { .. } => "language_needs_local_model",
            Self::LanguageNeedsDeepgram { .. } => "language_needs_deepgram",
            Self::QuitWatch(_) => "quit_watch",
            Self::Settings(_) => "settings",
            Self::LiveCallHold => "live_call_hold",
            Self::LiveCallProbe { .. } => "live_call_probe",
            Self::UnknownJob { .. } => "unknown_job",
        }
    }
}

impl DesktopJobError {
    /// Why a server request failed, for the log's `error.type` and
    /// `http.response.status_code`.
    #[must_use]
    pub(crate) const fn server_failure(&self) -> Option<crate::server_failure::ServerFailure> {
        if let Self::DriveGrant { failure } | Self::CallCaptions { failure } = self {
            Some(*failure)
        } else {
            None
        }
    }
}

const fn finalize_kind(error: &call_finalize::FinalizeError) -> &'static str {
    use call_finalize::FinalizeError;
    match error {
        FinalizeError::Io { .. } => "finalize_io",
        FinalizeError::Audio(_) => "finalize_audio",
        FinalizeError::Video(_) => "finalize_video",
        FinalizeError::Mp4Write { .. } => "finalize_mp4_write",
        FinalizeError::PartRead { .. } => "finalize_part_read",
        FinalizeError::Record { .. } => "finalize_record",
        FinalizeError::CleanMic { .. } => "finalize_clean_mic",
        FinalizeError::Unsupported => "finalize_unsupported",
        FinalizeError::Busy => "finalize_busy",
        FinalizeError::Recording => "finalize_recording",
        FinalizeError::NoMedia => "finalize_no_media",
        FinalizeError::MediaPath(_) => "finalize_bad_media_path",
        FinalizeError::StemCut(_) => "finalize_stem_cut",
        FinalizeError::VideoCut(_) => "finalize_video_cut",
        FinalizeError::TimedOut => "finalize_timed_out",
    }
}
