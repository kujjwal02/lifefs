//! What the app hears about a capture.

use std::path::PathBuf;

use lifefs_core::CallKey;
use stem_writer::StopMark;

use crate::PermissionService;

/// What the app hears about a capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureReport {
    /// The first sample of the call reached its folder.
    Started { call_key: CallKey, folder: PathBuf },
    /// The call ended and the helper is gone. The outbox has `capture_started` and the folder
    /// is ready for the transcript job.
    Stopped { call_key: CallKey, folder: PathBuf },
    /// The call ended and the helper is gone, but the outbox has no `capture_started` line: no
    /// sample arrived, or the outbox refused the line. No `capture_ended` was written. Queue
    /// no transcript job for this call.
    StoppedEmpty { call_key: CallKey },
    /// The quick restarts did not bring the call's audio back. Restarts go on every 30 s and
    /// after a device change. Sent once per outage; the outage's start is in the log line.
    AudioDown { call_key: CallKey },
    /// A helper recorded steadily after the outage of the last `AudioDown`.
    AudioBack { call_key: CallKey },
    /// Both stems were silent for five minutes. The capture goes on.
    BothStemsSilent { call_key: CallKey },
    /// The call audio stem was silent for one minute, sent once per call. The capture goes on.
    SystemAudioSilent { call_key: CallKey },
    /// The mic stem had no file for one minute while its permission did not read as denied or
    /// restricted, and the mic was not reported unavailable. Sent once per call.
    MicMissing { call_key: CallKey },
    /// The call audio stem had no file for one minute while its permission did not read as
    /// denied or restricted. Sent once per call.
    SystemAudioMissing { call_key: CallKey },
    /// A helper read a permission the capture needs as denied or restricted. Sent when the
    /// state changes, not at each segment start.
    PermissionMissing {
        call_key: CallKey,
        service: PermissionService,
    },
    /// The mic has no safe input, so the mic stem records a gap until one comes back. Sent once
    /// per loss.
    MicUnavailable { call_key: CallKey },
    /// Window video stopped until the next audio segment: macOS refused it or its restarts ran
    /// out. Sent once per call. The audio goes on.
    VideoFailed { call_key: CallKey },
    /// A user Stop or a resume was not written to the call folder, and the call job will find
    /// it in `KeptMarks`. A resume records either way.
    MarkKeptForJob { call_key: CallKey, mark: StopMark },
    /// A Stop or a resume neither its folder nor `KeptMarks` took. Read them with
    /// `take_unkept_marks`.
    MarksNotKept,
}
