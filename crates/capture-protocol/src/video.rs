//! The JSON lines the app and the `lifefs-capture video` process exchange.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
pub use video_capture::{VideoCodec, VideoGapCause, WindowChangeCause, WindowHint, WindowRecord};

use crate::{PermissionService, PermissionState, Platform};

/// App to the video process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VideoCommand {
    /// Record segment `segment` of the call's window into `folder`. The app gives audio and
    /// video the same number at the same moment; a video restart takes video's next free number
    /// instead, and `audio_segment` names the audio segment open now.
    Start {
        /// The call's log id, as in `AudioCommand::Start`.
        call_id: String,
        folder: PathBuf,
        segment: u32,
        audio_segment: u32,
        platform: Platform,
        window_hint: WindowHint,
    },
    /// The huddle watcher saw the call's window reopen with this id. The open segment records
    /// it from now on.
    Window { window_hint: WindowHint },
    /// Close the segment and wait for the next command. Closing stdin also stops, and then the
    /// process exits. The app also sends it when the audio process reports a sleep.
    Stop,
    /// Append the flight recorder's lines since the last dump into `path` to it. Valid in any
    /// state; the process answers nothing, and a failure only reaches its log.
    DumpRecorder { path: PathBuf },
    /// Debug mode: the log file keeps DEBUG lines until `until`, RFC 3339 UTC; `None` is off.
    /// The app sends it after `start` and at each change. Valid in any state; the process
    /// answers nothing.
    SetDebug { until: Option<String> },
}

/// The video process to the app.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VideoReport {
    /// The segment's first frame went to the encoder.
    Recording {
        segment: u32,
        window: WindowRecord,
        width_px: u32,
        height_px: u32,
        codec: VideoCodec,
        first_host_time_ns: u64,
    },
    /// A span the writer filled by repeating the last frame, reported when it ends.
    Gap {
        segment: u32,
        start_host_time_ns: u64,
        length_ms: f64,
        cause: VideoGapCause,
    },
    /// The stream stopped or stalled and the process rebuilds it. A `gap` with cause
    /// `stream_restart` or a `recording` ends the loss.
    StreamLost {
        segment: u32,
        cause: VideoRebuildCause,
    },
    /// The recorded window resized, closed, or came back. `window` is `None` while none
    /// matches the hint.
    WindowChanged {
        segment: u32,
        cause: WindowChangeCause,
        window: Option<WindowRecord>,
        width_px: Option<u32>,
        height_px: Option<u32>,
    },
    /// Screen recording's state, read at each start with the preflight call, which never prompts.
    Permission {
        service: PermissionService,
        state: PermissionState,
    },
    /// Every 1 s while a segment is open, also while the window is missing. The app restarts a
    /// process whose output, fragments and lookups all stall.
    Heartbeat {
        segment: u32,
        frames_captured: u64,
        /// Callbacks with nothing new: the window is there and unchanged.
        frames_idle: u64,
        /// Frames handed to the encoder, repeats included.
        frames_encoded: u64,
        /// Repeats of the last frame among `frames_encoded`.
        #[serde(default)]
        frames_repeated: u64,
        /// Frames `VideoToolbox` handed back. Unlike `frames_encoded`, it stops when the encoder
        /// hangs.
        frames_output: u64,
        fragments_written: u64,
        window_lookups: u64,
    },
    /// The segment is closed and `video.json` marks it so.
    Stopped { segment: u32 },
    Error {
        kind: VideoErrorKind,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum VideoErrorKind {
    /// A stdin line that is not a valid command, or a command that does not fit the state.
    BadCommand,
    /// Screen recording is not granted. The process waits for the next command.
    PermissionDenied,
    /// The segment could not start: its number is taken, or the folder is unwritable.
    SegmentStartFailed,
    /// The encoder or the writer could not start or failed. The process closes the segment and
    /// exits.
    EncoderFailed,
    /// A write to the segment failed. The process closes the segment and exits.
    WriteFailed,
    /// A store of `video.json` failed. The next checkpoint retries it.
    CheckpointFailed,
    /// The segment could not be marked closed. Launch repair finds it open.
    SegmentCloseFailed,
    /// The user stopped the capture through the system's sharing controls. The segment closes
    /// and the process waits for the next command.
    StoppedByUser,
    /// The stream needed a fifth rebuild within one episode. The process closes the segment and
    /// exits, so the app restarts it.
    StreamRebuildLimit,
    /// A stream stop took longer than its limit, so the capture may still run. The process
    /// closes the segment and exits, which ends the capture, and the app restarts it.
    StreamStopTimedOut,
}

/// Why the video process rebuilds its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoRebuildCause {
    /// The capture stream stopped with an error.
    StreamStopped,
    /// The stream could not take the window's new size.
    ResizeFailed,
    /// The stream delivered no frame for its stall limit.
    Stalled,
    /// A rebuilt stream failed to start.
    StartFailed,
}

impl VideoRebuildCause {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StreamStopped => "stream_stopped",
            Self::ResizeFailed => "resize_failed",
            Self::Stalled => "stalled",
            Self::StartFailed => "start_failed",
        }
    }
}

impl fmt::Display for VideoRebuildCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl fmt::Display for VideoErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::BadCommand => "bad_command",
            Self::PermissionDenied => "permission_denied",
            Self::SegmentStartFailed => "segment_start_failed",
            Self::EncoderFailed => "encoder_failed",
            Self::WriteFailed => "write_failed",
            Self::CheckpointFailed => "checkpoint_failed",
            Self::SegmentCloseFailed => "segment_close_failed",
            Self::StoppedByUser => "stopped_by_user",
            Self::StreamRebuildLimit => "stream_rebuild_limit",
            Self::StreamStopTimedOut => "stream_stop_timed_out",
        })
    }
}

/// Logs one video helper report for the call, under its log id as `log_audio_report` does.
/// Heartbeats stay DEBUG with no `event.name`.
pub fn log_video_report(call_id: &str, report: &VideoReport) {
    // One function per report: each `tracing` call expands to enough branches that two of them
    // in one body pass the cognitive complexity limit.
    match report {
        VideoReport::Recording {
            segment,
            window,
            width_px,
            height_px,
            codec,
            first_host_time_ns,
        } => log_recording(
            call_id,
            *segment,
            window,
            *width_px,
            *height_px,
            *codec,
            *first_host_time_ns,
        ),
        VideoReport::Gap {
            segment,
            length_ms,
            cause,
            ..
        } => log_gap(call_id, *segment, *length_ms, *cause),
        VideoReport::StreamLost { segment, cause } => log_stream_lost(call_id, *segment, *cause),
        VideoReport::WindowChanged {
            segment,
            cause,
            window,
            ..
        } => log_window_changed(call_id, *segment, *cause, window.as_ref()),
        VideoReport::Permission { service, state } => log_permission(call_id, *service, *state),
        VideoReport::Heartbeat { segment, .. } => log_heartbeat(call_id, *segment),
        VideoReport::Stopped { segment } => log_stopped(call_id, *segment),
        VideoReport::Error { kind, message } => log_error(call_id, *kind, message),
    }
}

fn log_recording(
    call_id: &str,
    segment: u32,
    window: &WindowRecord,
    width_px: u32,
    height_px: u32,
    codec: VideoCodec,
    first_host_time_ns: u64,
) {
    tracing::info!(
        event.name = "capture.video.recording",
        call.id = call_id,
        segment.number = segment,
        video.window_id = window.window_id,
        video.width_px = width_px,
        video.height_px = height_px,
        video.codec = %codec,
        video.first_host_time_ns = first_host_time_ns,
        "video recording"
    );
}

fn log_gap(call_id: &str, segment: u32, length_ms: f64, cause: VideoGapCause) {
    tracing::warn!(
        event.name = "capture.video.gap",
        call.id = call_id,
        segment.number = segment,
        video.gap_length_ms = length_ms,
        error.type = %cause,
        "video gap"
    );
}

fn log_stream_lost(call_id: &str, segment: u32, cause: VideoRebuildCause) {
    tracing::warn!(
        event.name = "capture.video.stream_lost",
        call.id = call_id,
        segment.number = segment,
        video.rebuild_cause = %cause,
        "video stream lost"
    );
}

fn log_window_changed(
    call_id: &str,
    segment: u32,
    cause: WindowChangeCause,
    window: Option<&WindowRecord>,
) {
    tracing::info!(
        event.name = "capture.video.window_changed",
        call.id = call_id,
        segment.number = segment,
        video.change_cause = %cause,
        video.window_id = window.map(|window| window.window_id),
        "video window changed"
    );
}

fn log_permission(call_id: &str, service: PermissionService, state: PermissionState) {
    tracing::info!(
        event.name = "capture.video.permission",
        call.id = call_id,
        permission.service = %service,
        permission.state = %state,
        "permission checked"
    );
}

fn log_heartbeat(call_id: &str, segment: u32) {
    tracing::debug!(
        call.id = call_id,
        segment.number = segment,
        "video heartbeat"
    );
}

fn log_stopped(call_id: &str, segment: u32) {
    tracing::info!(
        event.name = "capture.video.segment_closed",
        call.id = call_id,
        segment.number = segment,
        "video segment closed"
    );
}

fn log_error(call_id: &str, kind: VideoErrorKind, message: &str) {
    tracing::error!(
        event.name = "capture.video.error",
        call.id = call_id,
        error.type = %kind,
        exception.message = message,
        "video helper error"
    );
}
