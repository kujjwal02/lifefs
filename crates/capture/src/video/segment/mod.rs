//! One segment: a loop that owns the window stream, the encoder, the muxer and the segment
//! writer, from the `start` command to the stop.

mod encoding;
mod lookup;
mod output;
mod resize;
mod stream;

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use capture_protocol::{Platform, VideoCommand, VideoErrorKind, VideoReport, WindowHint};
use video_capture::mac::encoder::EncoderOutput;
use video_capture::mac::muxer::MuxerOutput;
use video_capture::mac::stream::{CapturedFrame, OutputSize, StreamEvent};
use video_capture::mac::window::WindowLookup;
use video_capture::{FrameCounts, SEGMENT_CLOSE_LIMIT, VideoSegmentWriter, VideoWriterError};

use self::encoding::{Part, PartStart};
use self::lookup::LookupState;
use self::output::{OpenGap, PendingNote};
use self::stream::RecordedWindow;
use super::stdio::{HelperInput, ReportWriter, StopCount};
use crate::app_requests;

const TICK: Duration = Duration::from_millis(20);
/// 1 s, so the app's per-second video metric rows each get fresh counters.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
/// No callback for this long after a complete frame, while the window is on screen, means the
/// stream hangs (Loom). A hidden window is checked on the same timer, but never rebuilt.
const STALL_LIMIT: Duration = Duration::from_secs(5);
const REBUILD_LIMIT: u32 = 4;

pub(super) struct SegmentRequest {
    pub(super) folder: std::path::PathBuf,
    pub(super) number: u32,
    pub(super) audio_segment: u32,
    pub(super) call_id: String,
    pub(super) platform: Platform,
    pub(super) hint: WindowHint,
}

pub(super) enum SegmentEnd {
    Stopped,
    StdinClosed,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SegmentError {
    #[error("the segment could not start: {0}")]
    Start(#[source] VideoWriterError),
    #[error("{0}")]
    Encoder(String),
    #[error("a write failed: {0}")]
    Write(#[source] VideoWriterError),
    #[error("the segment could not close: {0}")]
    Close(#[source] VideoWriterError),
    #[error("the stream needed rebuild {count} within one episode; the limit is {REBUILD_LIMIT}")]
    RebuildLimit { count: u32 },
    #[error("{0}; the process exits so the capture ends with it")]
    StreamStopTimedOut(String),
    #[error(transparent)]
    Report(#[from] anyhow::Error),
}

impl SegmentError {
    /// The error report for the app. `None` when the report itself failed.
    pub(super) fn kind(&self) -> Option<VideoErrorKind> {
        match self {
            Self::Start(_) => Some(VideoErrorKind::SegmentStartFailed),
            Self::Encoder(_) => Some(VideoErrorKind::EncoderFailed),
            Self::Write(_) => Some(VideoErrorKind::WriteFailed),
            Self::Close(_) => Some(VideoErrorKind::SegmentCloseFailed),
            Self::RebuildLimit { .. } => Some(VideoErrorKind::StreamRebuildLimit),
            Self::StreamStopTimedOut(_) => Some(VideoErrorKind::StreamStopTimedOut),
            Self::Report(_) => None,
        }
    }
}

/// Why the loop ends a segment, and when the close must be done by.
#[derive(Debug, Clone, Copy)]
struct SegmentStop {
    cause: StopCause,
    close_by: Instant,
}

impl SegmentStop {
    fn new(cause: StopCause, received: Instant) -> Self {
        Self {
            cause,
            close_by: received + SEGMENT_CLOSE_LIMIT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopCause {
    Command,
    StdinClosed,
    /// The system's sharing controls ended the capture.
    User,
    /// A stream start in the segment, after a closed window or a rebuild, found Screen
    /// Recording refused.
    ScreenRecordingRefused,
}

impl StopCause {
    fn as_str(self) -> &'static str {
        match self {
            Self::Command => "stop",
            Self::StdinClosed => "stdin_closed",
            Self::User => "user",
            Self::ScreenRecordingRefused => "screen_recording_refused",
        }
    }
}

/// The status of the stream's last callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameStatus {
    /// None since the stream started.
    NotYet,
    Complete,
    /// Nothing new. A still window sends one and then nothing until its picture changes.
    Idle,
    /// Blank or suspended: the window is hidden or the screen is locked.
    Hidden,
}

struct Channels {
    stream: Sender<(u64, StreamEvent)>,
    stream_rx: Receiver<(u64, StreamEvent)>,
    encoded: Sender<EncoderOutput>,
    encoded_rx: Receiver<EncoderOutput>,
    muxed: Sender<MuxerOutput>,
    muxed_rx: Receiver<MuxerOutput>,
    lookups: Sender<(u64, WindowLookup)>,
    lookups_rx: Receiver<(u64, WindowLookup)>,
}

impl Channels {
    fn new() -> Self {
        let (stream, stream_rx) = mpsc::channel();
        let (encoded, encoded_rx) = mpsc::channel();
        let (muxed, muxed_rx) = mpsc::channel();
        let (lookups, lookups_rx) = mpsc::channel();
        Self {
            stream,
            stream_rx,
            encoded,
            encoded_rx,
            muxed,
            muxed_rx,
            lookups,
            lookups_rx,
        }
    }
}

struct Segment<'a> {
    request: &'a SegmentRequest,
    /// Skips a new stream call once a stop is read, so a loop pass that chains calls still
    /// leaves the close its budget.
    stop_count: StopCount<'a>,
    /// The request's hint, or the latest the app sent since.
    hint: WindowHint,
    reports: &'a ReportWriter,
    channels: Channels,
    started: Instant,
    writer: Option<VideoSegmentWriter>,
    pending_notes: Vec<PendingNote>,
    window: Option<RecordedWindow>,
    /// The last window recorded, kept while none is, to tell a return from a replacement.
    last_window_id: Option<u32>,
    part: Option<Part>,
    parts_awaiting_init: VecDeque<PartStart>,
    last_frame: Option<CapturedFrame>,
    last_encoded_ns: Option<u64>,
    /// Host time of the last new frame from the stream, repeats not counted.
    last_captured_ns: Option<u64>,
    last_status: FrameStatus,
    counts: FrameCounts,
    fragments_written: u64,
    is_recording_reported: bool,
    gap: Option<OpenGap>,
    last_callback: Instant,
    rebuilds_in_episode: u32,
    last_rebuild: Option<Instant>,
    lookup: LookupState,
    /// A size the window's frames ask for, and since when.
    pending_size: Option<(OutputSize, Instant)>,
    next_heartbeat: Duration,
    /// Tags each stream's callbacks, so a stopped stream's late frames are ignored.
    next_stream_generation: u64,
}

pub(super) fn record_segment(
    request: &SegmentRequest,
    reports: &ReportWriter,
    inputs: &Receiver<HelperInput>,
    stop_count: StopCount<'_>,
) -> Result<SegmentEnd, SegmentError> {
    // Every line of the segment carries the call, so it joins the call's trace.
    let _span = tracing::info_span!(
        "capture.segment",
        call.id = %request.call_id,
        segment.number = request.number
    )
    .entered();
    let mut segment = Segment::new(request, reports, stop_count);
    tracing::info!(
        segment.number = request.number,
        call.id = request.call_id,
        video.window_hint.bundle_id = request.hint.bundle_id,
        video.window_hint.window_id = request.hint.window_id,
        "video.segment_requested"
    );
    let outcome = segment.run(inputs);
    let stop = outcome.as_ref().ok().copied();
    let close_by = stop.map_or_else(
        || Instant::now() + SEGMENT_CLOSE_LIMIT,
        |stop| stop.close_by,
    );
    let closed = segment.close(stop.map(|stop| stop.cause), close_by);
    match (outcome.map(|stop| stop.cause), closed) {
        (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        (Ok(StopCause::StdinClosed), Ok(())) => Ok(SegmentEnd::StdinClosed),
        (Ok(StopCause::Command), Ok(())) => Ok(SegmentEnd::Stopped),
        (Ok(StopCause::User), Ok(())) => {
            reports.error(
                VideoErrorKind::StoppedByUser,
                "the capture was stopped through the system's sharing controls".to_owned(),
            )?;
            Ok(SegmentEnd::Stopped)
        }
        (Ok(StopCause::ScreenRecordingRefused), Ok(())) => {
            reports.error(
                VideoErrorKind::PermissionDenied,
                format!(
                    "screen recording was refused at a stream start: segment {} ended",
                    request.number
                ),
            )?;
            Ok(SegmentEnd::Stopped)
        }
    }
}

impl<'a> Segment<'a> {
    fn new(
        request: &'a SegmentRequest,
        reports: &'a ReportWriter,
        stop_count: StopCount<'a>,
    ) -> Self {
        let now = Instant::now();
        Self {
            request,
            stop_count,
            hint: request.hint.clone(),
            reports,
            channels: Channels::new(),
            started: now,
            writer: None,
            pending_notes: Vec::new(),
            window: None,
            last_window_id: None,
            part: None,
            parts_awaiting_init: VecDeque::new(),
            last_frame: None,
            last_encoded_ns: None,
            last_captured_ns: None,
            last_status: FrameStatus::NotYet,
            counts: FrameCounts::default(),
            fragments_written: 0,
            is_recording_reported: false,
            gap: None,
            last_callback: now,
            rebuilds_in_episode: 0,
            last_rebuild: None,
            lookup: LookupState::new(now),
            pending_size: None,
            next_heartbeat: HEARTBEAT_INTERVAL,
            next_stream_generation: 0,
        }
    }

    fn run(&mut self, inputs: &Receiver<HelperInput>) -> Result<SegmentStop, SegmentError> {
        loop {
            match self.channels.stream_rx.recv_timeout(TICK) {
                Ok((generation, event)) => {
                    if let Some(stop) = self.stream_event(generation, event)? {
                        return Ok(stop);
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }
            while let Ok((generation, event)) = self.channels.stream_rx.try_recv() {
                if let Some(stop) = self.stream_event(generation, event)? {
                    return Ok(stop);
                }
            }
            self.drain_encoded()?;
            self.drain_muxed()?;
            while let Ok((id, lookup)) = self.channels.lookups_rx.try_recv() {
                if let Some(stop) = self.lookup_done(id, lookup)? {
                    return Ok(stop);
                }
            }
            self.tick()?;
            #[cfg(debug_assertions)]
            crate::inject::apply_due_video_events();
            if let Some(stop) = self.follow_input(inputs.try_recv())? {
                return Ok(stop);
            }
        }
    }

    /// Handles one stdin input read during the segment. `Some` ends the segment.
    fn follow_input(
        &mut self,
        input: Result<HelperInput, TryRecvError>,
    ) -> Result<Option<SegmentStop>, SegmentError> {
        match input {
            Ok(HelperInput::Command {
                command: VideoCommand::Stop,
                received,
                ..
            }) => return Ok(Some(SegmentStop::new(StopCause::Command, received))),
            Ok(HelperInput::Command {
                command: VideoCommand::Window { window_hint },
                ..
            }) => self.follow_hint(window_hint),
            Ok(HelperInput::Command {
                command: VideoCommand::DumpRecorder { path },
                ..
            }) => app_requests::spawn_recorder_dump(path),
            Ok(HelperInput::Command {
                command: VideoCommand::SetDebug { until },
                ..
            }) => app_requests::follow_debug_mode(until.as_deref()),
            Ok(HelperInput::Command {
                command: VideoCommand::Start { segment, .. },
                ..
            }) => {
                self.reports.error(
                    VideoErrorKind::BadCommand,
                    format!(
                        "start of segment {segment} arrived while segment {} is open",
                        self.request.number
                    ),
                )?;
            }
            Err(TryRecvError::Empty) => {}
            Ok(HelperInput::StdinClosed { received }) => {
                return Ok(Some(SegmentStop::new(StopCause::StdinClosed, received)));
            }
            Err(TryRecvError::Disconnected) => {
                return Ok(Some(SegmentStop::new(
                    StopCause::StdinClosed,
                    Instant::now(),
                )));
            }
        }
        Ok(None)
    }

    /// Repeats, the stall watch, lookups, size changes and heartbeats.
    fn tick(&mut self) -> Result<(), SegmentError> {
        self.repeat_last_frame()?;
        let now = Instant::now();
        self.watch_stall(now);
        self.end_rebuild_episode(now);
        self.run_due_lookup(now);
        self.follow_settled_size(now)?;
        if self.started.elapsed() >= self.next_heartbeat {
            self.next_heartbeat += HEARTBEAT_INTERVAL;
            self.reports.send(&VideoReport::Heartbeat {
                segment: self.request.number,
                frames_captured: self.counts.captured,
                frames_idle: self.counts.idle,
                frames_encoded: self.counts.encoded,
                frames_repeated: self.counts.repeated,
                frames_output: self.counts.output,
                fragments_written: self.fragments_written,
                window_lookups: self.lookup.count,
            })?;
        }
        Ok(())
    }
}
