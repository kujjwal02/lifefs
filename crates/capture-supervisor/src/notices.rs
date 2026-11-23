//! What the user hears about a running capture, and the flight recorder dumps behind it. A
//! notice goes out when a condition starts, not at every helper line that repeats it: the
//! helpers read permissions at each segment start and retry a missing mic every 15 s. Silent
//! call audio, a stem with no file and failed video need no new act after the first notice, so
//! each goes out once per call.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use capture_protocol::{AudioCommand, PermissionService, PermissionState, VideoCommand};

use crate::CaptureReport;
use crate::run::CallRun;
use crate::stem_watch::{ExplainedMissing, StemWarning};

/// Whether the mic stem has an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MicInput {
    /// A mic delivers, or none was reported missing yet.
    Available,
    /// The helper reported no safe input. A `recording` or `device_changed` on the mic ends it.
    Unavailable,
}

/// A call's recorder dumps are kept as long as the daily logs they explain.
const RECORDER_DUMPS_KEPT_FOR: Duration = Duration::from_hours(14 * 24);
/// A call's dump folder is named by its log id: 32 lowercase hex characters.
const LOG_ID_LEN: usize = 32;

/// A notice the user gets at most once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum OncePerCall {
    SystemAudioSilent,
    MicMissing,
    SystemAudioMissing,
    VideoFailed,
}

/// Whether a permission was last read as missing. Only a grant ends a missing access: an
/// unknown read between two denials says nothing new to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Missing,
    Granted,
}

impl Access {
    const fn of(state: PermissionState) -> Option<Self> {
        match state {
            PermissionState::Denied | PermissionState::Restricted => Some(Self::Missing),
            PermissionState::Granted => Some(Self::Granted),
            PermissionState::NotDetermined | PermissionState::Unknown => None,
        }
    }
}

/// Which helper a recorder dump asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DumpedHelper {
    Audio,
    Video,
}

impl DumpedHelper {
    const fn file_name(self) -> &'static str {
        match self {
            Self::Audio => "recorder-capture-audio.jsonl",
            Self::Video => "recorder-capture-video.jsonl",
        }
    }
}

/// The conditions of one call the user was told about.
#[derive(Debug)]
pub(crate) struct Notices {
    permissions: HashMap<PermissionService, Access>,
    mic: MicInput,
    told: HashSet<OncePerCall>,
}

impl Notices {
    pub(crate) fn new() -> Self {
        Self {
            permissions: HashMap::new(),
            mic: MicInput::Available,
            told: HashSet::new(),
        }
    }
}

impl CallRun {
    /// Reports each stem warning. Both stems silent and a missing stem also dump the audio
    /// helper's recorder, whose level lines show which stem went quiet or never opened.
    pub(crate) fn note_stem_warnings(&mut self, warnings: Vec<StemWarning>) {
        for warning in warnings {
            match warning {
                StemWarning::BothStemsSilent => {
                    self.ask_recorder_dump(DumpedHelper::Audio);
                    self.report(CaptureReport::BothStemsSilent {
                        call_key: self.call_key.clone(),
                    });
                }
                StemWarning::SystemAudioSilent => self.note_once(OncePerCall::SystemAudioSilent),
                StemWarning::MicMissing => self.note_once(OncePerCall::MicMissing),
                StemWarning::SystemAudioMissing => {
                    self.note_once(OncePerCall::SystemAudioMissing);
                }
            }
        }
    }

    /// The missing stems another notice explains: a mic reported unavailable or a denied
    /// permission has its own notice, so the stem watch does not warn for it.
    pub(crate) fn explained_missing(&self) -> ExplainedMissing {
        ExplainedMissing {
            is_mic_explained: self.notices.mic != MicInput::Available
                || self.is_access_missing(PermissionService::Microphone),
            is_system_audio_explained: self.is_access_missing(PermissionService::AudioCapture),
        }
    }

    /// Whether `service` last read as denied or restricted, which `note_permission` reported.
    /// A service never read, or read only as unknown or not determined, is not missing.
    fn is_access_missing(&self, service: PermissionService) -> bool {
        self.notices.permissions.get(&service) == Some(&Access::Missing)
    }

    /// Reports a notice the first time its condition comes up in this call.
    pub(crate) fn note_once(&mut self, notice: OncePerCall) {
        if !self.notices.told.insert(notice) {
            return;
        }
        match notice {
            // The level lines in the recorder show which stem never opened.
            OncePerCall::MicMissing | OncePerCall::SystemAudioMissing => {
                self.ask_recorder_dump(DumpedHelper::Audio);
            }
            OncePerCall::SystemAudioSilent | OncePerCall::VideoFailed => {}
        }
        let call_key = self.call_key.clone();
        self.report(match notice {
            OncePerCall::SystemAudioSilent => CaptureReport::SystemAudioSilent { call_key },
            OncePerCall::MicMissing => CaptureReport::MicMissing { call_key },
            OncePerCall::SystemAudioMissing => CaptureReport::SystemAudioMissing { call_key },
            OncePerCall::VideoFailed => CaptureReport::VideoFailed { call_key },
        });
    }

    /// A helper read a permission. A denied or restricted one is reported when access goes
    /// missing; the other states need nothing from the user. A Screen Recording refusal also
    /// stops the video, and that one cause gets one notice, so no `VideoFailed` follows it.
    pub(crate) fn note_permission(&mut self, service: PermissionService, state: PermissionState) {
        let Some(access) = Access::of(state) else {
            return;
        };
        if self.notices.permissions.insert(service, access) == Some(access) {
            return;
        }
        match access {
            Access::Missing => {
                if service == PermissionService::ScreenRecording {
                    self.notices.told.insert(OncePerCall::VideoFailed);
                }
                self.report(CaptureReport::PermissionMissing {
                    call_key: self.call_key.clone(),
                    service,
                });
            }
            Access::Granted => {}
        }
    }

    /// The mic stem gained or lost its input. A loss is reported once and dumps the recorder.
    pub(crate) fn note_mic(&mut self, input: MicInput) {
        let before = std::mem::replace(&mut self.notices.mic, input);
        match (before, input) {
            (MicInput::Available, MicInput::Unavailable) => {
                self.ask_recorder_dump(DumpedHelper::Audio);
                self.report(CaptureReport::MicUnavailable {
                    call_key: self.call_key.clone(),
                });
            }
            (MicInput::Available | MicInput::Unavailable, MicInput::Available)
            | (MicInput::Unavailable, MicInput::Unavailable) => {}
        }
    }

    /// Asks a running helper to write its flight recorder into the call's debug folder, named by
    /// the log id. The helper answers nothing; a failure reaches only its own log.
    pub(crate) fn ask_recorder_dump(&mut self, dumped: DumpedHelper) {
        let Some(path) = self.recorder_dump_path(dumped) else {
            return;
        };
        let sent = match dumped {
            DumpedHelper::Audio => self
                .helper
                .as_mut()
                .map(|helper| helper.send(&AudioCommand::DumpRecorder { path })),
            DumpedHelper::Video => self
                .video
                .live_helper()
                .map(|helper| helper.send(&VideoCommand::DumpRecorder { path })),
        };
        if let Some(Err(error)) = sent {
            tracing::debug!(exception.message = %error, "a capture helper took no recorder dump");
        }
    }

    fn recorder_dump_path(&self, dumped: DumpedHelper) -> Option<PathBuf> {
        let folder = self.shared.helper_log_folders.debug.join(&self.log_id);
        if let Err(error) = std::fs::create_dir_all(&folder) {
            tracing::warn!(exception.message = %error, "the capture recorder folder was not made");
            return None;
        }
        Some(folder.join(dumped.file_name()))
    }
}

/// Deletes the dump folders of calls last written before the retention. Only folders named by a
/// log id are touched: the debug folder also holds the panic dumps of every process.
pub(crate) fn prune_recorder_dumps(debug: &Path) {
    let Ok(entries) = std::fs::read_dir(debug) else {
        return;
    };
    let Some(cutoff) = SystemTime::now().checked_sub(RECORDER_DUMPS_KEPT_FOR) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_call_folder = name.to_str().is_some_and(|name| {
            name.len() == LOG_ID_LEN
                && name
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        });
        if !(is_call_folder && entry.path().is_dir()) {
            continue;
        }
        // A dump appends to a file of a reused log id, which leaves the folder's own time alone.
        if last_written(&entry.path()).is_none_or(|written| written >= cutoff) {
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(entry.path()) {
            tracing::warn!(exception.message = %error, "an old capture recorder folder was not deleted");
        }
    }
}

/// The newest modified time of the folder and the files in it. `None` when one cannot be read,
/// so the folder is kept.
fn last_written(folder: &Path) -> Option<SystemTime> {
    let folder_time = std::fs::metadata(folder)
        .and_then(|metadata| metadata.modified())
        .ok()?;
    std::fs::read_dir(folder)
        .ok()?
        .map(|entry| entry.and_then(|entry| entry.metadata()?.modified()))
        .try_fold(folder_time, |newest, modified| {
            Some(newest.max(modified.ok()?))
        })
}
