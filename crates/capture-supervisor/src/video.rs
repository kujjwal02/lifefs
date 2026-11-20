//! The call's window video: one `lifefs-capture video` process beside the audio helper.
//!
//! Video follows the audio. It starts when an audio segment is open and the huddle watcher has
//! named the call's window, and it stops whenever the audio helper is dropped, so a pause or a
//! stop leaves no process that writes frames.

use std::time::Duration;

use capture_protocol::{VideoCommand, VideoErrorKind, VideoReport, WindowHint};

use crate::helper::{Helper, HelperExit, HelperOutput, VIDEO_SUBCOMMAND};
use crate::run::{CallRun, Input};
use VideoTrack as S;
use VideoTrackEvent as E;

/// The video helper gets its stop before the audio helper closes, so it needs little more.
const VIDEO_CLOSE_LIMIT: Duration = Duration::from_secs(4);

/// Where the window video of one call stands.
///
/// A video process exists only in `Starting`, `Recording` and `Stalled`.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Off`, `Failed` | `StartSent` | `Starting` |
/// | `Off`, `Failed` | `StartFailed` | `Failed` |
/// | `Starting`, `Recording`, `Stalled` | `FramesFlowing` | `Recording` |
/// | `Starting`, `Recording`, `Stalled` | `StreamLost` | `Stalled` |
/// | `Starting`, `Recording`, `Stalled` | `HelperFailed` | `Failed` |
/// | any | `Stopped` | `Off` |
///
/// Every other pair is an error and leaves the state as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTrack {
    /// No video process. The call has no window yet, or its audio is not recording.
    Off,
    /// The process was told to start a segment and has encoded no frame yet.
    Starting,
    /// Frames reach the segment.
    Recording,
    /// The capture stream stopped and the process rebuilds it.
    Stalled,
    /// The process failed. Video stays off until the next audio segment opens.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTrackEvent {
    /// The process runs and has its `start` command.
    StartSent,
    /// The process did not spawn or did not take `start`.
    StartFailed,
    /// The segment's first frame was encoded, or a gap ended.
    FramesFlowing,
    StreamLost,
    /// The process exited, or reported an error it does not recover from.
    HelperFailed,
    /// The audio helper was dropped, so the video process was closed with it.
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("video in state {state:?} has no rule for event {event:?}")]
pub struct VideoTrackError {
    pub state: VideoTrack,
    pub event: VideoTrackEvent,
}

/// The next state of the video track.
///
/// # Errors
///
/// Returns `VideoTrackError` when the state has no rule for the event.
pub const fn video_step(
    current: VideoTrack,
    event: VideoTrackEvent,
) -> Result<VideoTrack, VideoTrackError> {
    match (current, event) {
        (S::Off | S::Failed, E::StartSent) => Ok(S::Starting),
        (S::Starting | S::Recording | S::Stalled, E::FramesFlowing) => Ok(S::Recording),
        (S::Starting | S::Recording | S::Stalled, E::StreamLost) => Ok(S::Stalled),
        (S::Off | S::Failed, E::StartFailed)
        | (S::Starting | S::Recording | S::Stalled, E::HelperFailed) => Ok(S::Failed),
        (S::Off | S::Starting | S::Recording | S::Stalled | S::Failed, E::Stopped) => Ok(S::Off),
        (S::Starting | S::Recording | S::Stalled, E::StartSent | E::StartFailed)
        | (S::Off | S::Failed, E::FramesFlowing | E::StreamLost | E::HelperFailed) => {
            Err(VideoTrackError {
                state: current,
                event,
            })
        }
    }
}

/// The audio segment the video pairs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioSegment {
    Closed,
    Open { number: u32 },
}

/// The window the huddle watcher last named for the call.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallWindow {
    Unseen,
    Seen(WindowHint),
}

/// The video half of a `CallRun`.
pub(crate) struct VideoRun {
    track: VideoTrack,
    /// `Some` in `Starting`, `Recording` and `Stalled` only.
    helper: Option<Helper>,
    /// Counts video helpers, so a line of a closed one is dropped.
    generation: u32,
    window: CallWindow,
    audio_segment: AudioSegment,
}

impl VideoRun {
    pub(crate) const fn new() -> Self {
        Self {
            track: VideoTrack::Off,
            helper: None,
            generation: 0,
            window: CallWindow::Unseen,
            audio_segment: AudioSegment::Closed,
        }
    }

    fn apply(&mut self, event: VideoTrackEvent) {
        match video_step(self.track, event) {
            Ok(next) => self.move_to(next),
            Err(error) => tracing::debug!(exception.message = %error, "video event refused"),
        }
    }

    fn move_to(&mut self, next: VideoTrack) {
        if next != self.track {
            tracing::info!(
                lifecycle.from = ?self.track,
                lifecycle.to = ?next,
                "video track moved"
            );
        }
        self.track = next;
    }
}

impl CallRun {
    /// The audio helper has its `start` for `segment`. Video starts beside it when the call's
    /// window is known.
    pub(crate) fn audio_segment_opened(&mut self, segment: u32) {
        self.video.audio_segment = AudioSegment::Open { number: segment };
        self.start_video();
    }

    /// The huddle watcher named the call's window, for the first time or after it reopened.
    pub(crate) fn window_seen(&mut self, window_hint: WindowHint) {
        let seen = CallWindow::Seen(window_hint.clone());
        if self.video.window == seen {
            return;
        }
        self.video.window = seen;
        match self.video.track {
            VideoTrack::Off => self.start_video(),
            VideoTrack::Starting | VideoTrack::Recording | VideoTrack::Stalled => {
                self.send_video(&VideoCommand::Window { window_hint });
            }
            // A failed process is not started again within one audio segment.
            VideoTrack::Failed => {}
        }
    }

    /// Spawns the video process and sends its `start`, when a window is known, an audio segment
    /// is open and no video process runs.
    fn start_video(&mut self) {
        let (CallWindow::Seen(window_hint), AudioSegment::Open { number }) =
            (self.video.window.clone(), self.video.audio_segment)
        else {
            return;
        };
        match self.video.track {
            VideoTrack::Off | VideoTrack::Failed => {}
            VideoTrack::Starting | VideoTrack::Recording | VideoTrack::Stalled => return,
        }
        match self.spawn_video(number, window_hint) {
            Ok(helper) => self.video_started(helper),
            Err(error) => {
                tracing::warn!(exception.message = %error, "video helper did not start");
                self.video.apply(VideoTrackEvent::StartFailed);
            }
        }
    }

    fn video_started(&mut self, helper: Helper) {
        tracing::info!(process.pid = helper.pid(), "video helper spawned");
        self.video.helper = Some(helper);
        self.video.apply(VideoTrackEvent::StartSent);
    }

    fn spawn_video(
        &mut self,
        audio_segment: u32,
        window_hint: WindowHint,
    ) -> std::io::Result<Helper> {
        // A fresh call gives video the audio segment's number. After a video failure that
        // number is taken, so video takes its own next free one.
        let segment = video_capture::next_segment_number(&self.folder)
            .map_err(std::io::Error::other)?
            .max(audio_segment);
        self.video.generation += 1;
        let generation = self.video.generation;
        let inputs = self.inputs_from_helper.clone();
        let mut helper = Helper::spawn(
            &self.shared.helper,
            VIDEO_SUBCOMMAND,
            &self.shared.helper_log_folders,
            &self.shared.stderr_log,
            move |output| {
                // The call thread is gone when the call ended.
                inputs.send(Input::Video { generation, output }).ok();
            },
        )?;
        let start = VideoCommand::Start {
            call_id: self.call_key.as_str().to_owned(),
            folder: self.folder.clone(),
            segment,
            audio_segment,
            platform: crate::lines::platform_of(&self.call_key),
            window_hint,
        };
        if let Err(error) = helper.send(&start) {
            helper.kill();
            return Err(error);
        }
        Ok(helper)
    }

    fn send_video(&mut self, command: &VideoCommand) {
        let Some(helper) = self.video.helper.as_mut() else {
            return;
        };
        if let Err(error) = helper.send(command) {
            tracing::warn!(exception.message = %error, "the video helper took no command");
        }
    }

    /// Takes one output of the video helper. A line of a closed helper is dropped.
    pub(crate) fn take_video_output(&mut self, generation: u32, output: HelperOutput) {
        if generation != self.video.generation {
            return;
        }
        match output {
            HelperOutput::Closed => self.fail_video(),
            HelperOutput::Line(line) => match capture_protocol::decode::<VideoReport>(&line) {
                Ok(report) => self.take_video_report(&report.message),
                Err(error) => tracing::warn!(
                    exception.message = %error,
                    "ignored a video helper line that is not valid"
                ),
            },
        }
    }

    fn take_video_report(&mut self, report: &VideoReport) {
        capture_protocol::log_video_report(self.call_key.as_str(), report);
        match report {
            VideoReport::Recording { .. } | VideoReport::Gap { .. } => {
                self.video.apply(VideoTrackEvent::FramesFlowing);
            }
            VideoReport::StreamLost { .. } => self.video.apply(VideoTrackEvent::StreamLost),
            VideoReport::Error { kind, .. } => match kind {
                // The process closed its segment and exits, or waits for a command that this
                // supervisor sends only with the next audio segment.
                VideoErrorKind::PermissionDenied
                | VideoErrorKind::SegmentStartFailed
                | VideoErrorKind::EncoderFailed
                | VideoErrorKind::WriteFailed
                | VideoErrorKind::StoppedByUser
                | VideoErrorKind::StreamRebuildLimit
                | VideoErrorKind::StreamStopTimedOut => self.fail_video(),
                VideoErrorKind::BadCommand
                | VideoErrorKind::CheckpointFailed
                | VideoErrorKind::SegmentCloseFailed => {}
            },
            VideoReport::WindowChanged { .. }
            | VideoReport::Permission { .. }
            | VideoReport::Heartbeat { .. }
            | VideoReport::Stopped { .. } => {}
        }
    }

    /// Ends a video process that failed. The audio goes on without it.
    fn fail_video(&mut self) {
        let Some(helper) = self.video.helper.take() else {
            return;
        };
        self.video.generation += 1;
        match helper.close(&VideoCommand::Stop, VIDEO_CLOSE_LIMIT) {
            HelperExit::Clean => {}
            HelperExit::Forced => self.repair_video(),
        }
        self.video.apply(VideoTrackEvent::HelperFailed);
    }

    /// Sends the video process its stop and returns at once. `close_video` waits for the exit.
    pub(crate) fn ask_video_to_stop(&mut self) {
        self.send_video(&VideoCommand::Stop);
    }

    /// Closes the video process, if one runs. When this returns no process writes frames.
    pub(crate) fn close_video(&mut self, limit: Duration) {
        self.video.audio_segment = AudioSegment::Closed;
        // Lines the closed helper already queued are stale.
        self.video.generation += 1;
        match self.video.helper.take() {
            Some(helper) if limit.is_zero() => {
                helper.kill();
                self.repair_video();
            }
            Some(helper) => match helper.close(&VideoCommand::Stop, limit.min(VIDEO_CLOSE_LIMIT)) {
                HelperExit::Clean => {}
                HelperExit::Forced => self.repair_video(),
            },
            None => {}
        }
        self.video.apply(VideoTrackEvent::Stopped);
    }

    /// A killed video process leaves an open segment, which repair closes.
    fn repair_video(&self) {
        if let Err(error) = video_capture::repair_folder(&self.folder) {
            tracing::warn!(exception.message = %error, "call folder video repair failed");
        }
    }
}
