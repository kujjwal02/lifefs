//! What one telemetry line tells the detectors. A line is read once, at the host's entry, into
//! these closed types; a rule never reads a field name or a code.

mod fields;
mod read;

use jiff::{SignedDuration, Timestamp};

use crate::captions::{CaptionFrames, CaptionSource, HuddleHealth, MeetCaptionsShown};
use crate::context::{CallPlatform, ExtensionLink};
use crate::ids::{CallLogId, TraceKey};
use crate::line_names as names;

pub(crate) use read::read;
pub(crate) use stem_timing::{PermissionService, PermissionState, Stem};

/// Why a detector line was refused. The line then changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineError {
    #[error("line `{line}`: field `{field}` is {found:?}; valid options: {options}")]
    UnknownCode {
        line: &'static str,
        field: &'static str,
        found: String,
        options: String,
    },
    #[error("line `{line}`: field `{field}` is not {expected}")]
    WrongType {
        line: &'static str,
        field: &'static str,
        expected: &'static str,
    },
    #[error("line `{line}`: field `{field}` is missing")]
    MissingField {
        line: &'static str,
        field: &'static str,
    },
}

/// A line the detectors refused to read, with what the owner needs to log it against its call.
#[derive(Debug, Clone)]
pub struct RefusedLine {
    /// The line's own time.
    pub at: Timestamp,
    /// The call the line names, when it carries a trace id.
    pub trace: Option<TraceKey>,
    pub error: LineError,
}

/// One line the detectors read.
#[derive(Debug, Clone)]
pub(crate) struct DetectorLine {
    pub(crate) at: Timestamp,
    /// The line's name, kept as the evidence of what it changes.
    pub(crate) name: &'static str,
    pub(crate) body: LineBody,
}

#[derive(Debug, Clone)]
pub(crate) enum LineBody {
    Call {
        about: CallRef,
        signal: CallSignal,
    },
    /// A call's line with no trace id, so no call to give it to. It moves the clock only.
    Untraced,
    Global(GlobalSignal),
}

/// The call a line is about, and what the line says of it.
#[derive(Debug, Clone)]
pub(crate) struct CallRef {
    pub(crate) trace: TraceKey,
    pub(crate) call_id: Option<CallLogId>,
    pub(crate) platform: Option<CallPlatform>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CallSignal {
    Moment(CallMoment),
    Captions(CaptionReport),
    Meet(MeetSignal),
    Huddle(HuddleHealth),
    Audio(AudioSignal),
    Video(VideoSignal),
    /// A line of the call that no rule reads. It opens the call's slot and moves the clock.
    ClockOnly,
}

/// A step of the call itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallMoment {
    Started,
    /// The call opened again after it ended, as on a rejoin.
    Resumed,
    Ended,
    /// The user chose to stop recording the call.
    RecordingStopped,
    RecordingResumed,
}

impl CallMoment {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Started => names::CALL_STARTED,
            Self::Resumed => names::CALL_RESUMED,
            Self::Ended => names::CALL_ENDED,
            Self::RecordingStopped => names::CALL_RECORDING_STOPPED,
            Self::RecordingResumed => names::CALL_RECORDING_RESUMED,
        }
    }
}

/// A `call.captions` line: the call's caption count so far, and whether captions arrive now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CaptionReport {
    pub(crate) count: Option<u64>,
    pub(crate) arrival: CaptionArrival,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptionArrival {
    /// Captions of a reopened log. They count, and say nothing about whether captions arrive.
    Backlog,
    /// The latest caption reached the app at `at`.
    Live { at: Timestamp },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MeetSignal {
    /// What the page reports. A field the line leaves out keeps its last value.
    Health {
        shown: Option<MeetCaptionsShown>,
        source: Option<CaptionSource>,
        frames: Option<CaptionFrames>,
    },
    Port(PortHold),
    Pages(PagePresence),
}

/// Whether an extension port holds the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PortHold {
    Held,
    Dropped,
}

/// Whether any Meet tab of the call is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PagePresence {
    Present,
    Away,
}

/// Whether macOS refuses a permission. `denied` and `restricted` read as refused. The others,
/// `unknown` included, read as not refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    NotRefused,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PermissionReport {
    pub(crate) service: PermissionService,
    pub(crate) access: Access,
}

/// Why the tap stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rebuild {
    /// A rate or format change, as every output switch brings.
    Routine,
    Fault,
}

/// What the supervisor does about a video helper that failed. Audio reports its outage with
/// `capture.audio.down` and `capture.audio.back` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restarts {
    /// It starts the helper again.
    Retrying,
    /// It gave up: the helper failed too often.
    Exhausted,
}

/// Both stems' levels over one heartbeat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LevelReading {
    /// `None`: the stem has no measured level in the interval.
    pub(crate) mic_peak_dbfs: Option<f64>,
    pub(crate) remote_peak_dbfs: Option<f64>,
    /// How long the user spoke in the interval.
    pub(crate) speech_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AudioSignal {
    Recording(Stem),
    DeviceChanged(Stem),
    StreamLost {
        stem: Stem,
        rebuild: Rebuild,
    },
    MicUnavailable,
    Permission(PermissionReport),
    Slept,
    Woke,
    Level(LevelReading),
    /// The supervisor logged `capture.audio.down`: the quick restarts did not bring the audio
    /// back, and it has been down since `since`.
    HelperDown {
        since: Timestamp,
    },
    /// The supervisor logged `capture.audio.back`: a `HelperDown` outage ended, by 60 s of
    /// recording in a row, a pause or a stop.
    HelperBack(capture_protocol::AudioOutageEnd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoSignal {
    Recording,
    StreamLost,
    /// The helper rebuilt the stream and frames flow again.
    StreamRestarted,
    Permission(PermissionReport),
    /// The helper's error names the Screen Recording permission.
    PermissionDenied,
    HelperFailed(Restarts),
}

/// A line that belongs to no call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlobalSignal {
    Extension(ExtensionLink),
    /// The host slept for `asleep`, ending at the line's time.
    HostSuspended {
        asleep: SignedDuration,
    },
}
