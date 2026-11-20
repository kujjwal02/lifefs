//! What the user hears about a running capture, and the flight recorder dumps behind it. A
//! notice goes out when a condition starts, not at every helper line that repeats it: the
//! helpers read permissions at each segment start and retry a missing mic every 15 s.

use std::collections::HashMap;
use std::path::PathBuf;

use capture_protocol::{AudioCommand, PermissionService, PermissionState, VideoCommand};

use crate::CaptureReport;
use crate::run::CallRun;
use crate::silence::SilenceWarning;

/// Whether the mic stem has an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MicInput {
    /// A mic delivers, or none was reported missing yet.
    Available,
    /// The helper reported no safe input. A `recording` or `device_changed` on the mic ends it.
    Unavailable,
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
    permissions: HashMap<PermissionService, PermissionState>,
    mic: MicInput,
}

impl Notices {
    pub(crate) fn new() -> Self {
        Self {
            permissions: HashMap::new(),
            mic: MicInput::Available,
        }
    }
}

impl CallRun {
    /// Reports each silence warning. Both stems silent also dumps the audio helper's recorder,
    /// whose level lines show which stem went quiet first.
    pub(crate) fn note_silence(&mut self, warnings: Vec<SilenceWarning>) {
        for warning in warnings {
            let call_key = self.call_key.clone();
            match warning {
                SilenceWarning::BothStems => {
                    self.ask_recorder_dump(DumpedHelper::Audio);
                    self.report(CaptureReport::BothStemsSilent { call_key });
                }
                SilenceWarning::SystemAudio => {
                    self.report(CaptureReport::SystemAudioSilent { call_key });
                }
            }
        }
    }

    /// A helper read a permission. A denied or restricted one is reported when its state
    /// changes; the other states need nothing from the user.
    pub(crate) fn note_permission(&mut self, service: PermissionService, state: PermissionState) {
        if self.notices.permissions.insert(service, state) == Some(state) {
            return;
        }
        match state {
            PermissionState::Denied | PermissionState::Restricted => {
                self.report(CaptureReport::PermissionMissing {
                    call_key: self.call_key.clone(),
                    service,
                });
            }
            PermissionState::Granted
            | PermissionState::NotDetermined
            | PermissionState::Unknown => {}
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
