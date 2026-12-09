//! The video half of a `CallRun`: the process, its state, and the work each transition names.

use std::time::{Duration, Instant};

use capture_protocol::{VideoCommand, VideoErrorKind, VideoReport, WindowHint};

use super::state::{AudioSegment, CallWindow, VideoFailure, VideoState};
use super::{VideoTrack, VideoTrackEvent};
use crate::helper::{Helper, HelperExit, HelperOutput};
use crate::helper_slot::{HelperRole, SlotSpawn};
use crate::notices::{DumpedHelper, OncePerCall};
use crate::run::{CallRun, Input, PAUSE_LIMIT, STOP_LIMIT};

/// A close mid-call blocks the call thread, which must get back to the audio reports.
const MID_CALL_CLOSE_LIMIT: Duration = Duration::from_secs(4);
/// After an audio failure the video process is healthy, so it gets a short clean close.
const AFTER_AUDIO_FAILURE_LIMIT: Duration = Duration::from_secs(1);
/// A process that failed has closed its segment or exits at stdin's close.
const FAILED_CLOSE_LIMIT: Duration = Duration::from_millis(500);

/// Why the video process is closed with the audio segment. Each reason has its own limit,
/// counted from the moment the close of the audio began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoClose {
    /// No frame may reach disk long after the click, so the pause's limit applies.
    Pause,
    /// The process's own close budget, within the stop's.
    Stop,
    AudioFailed,
    /// A sleep, a wake or a rotation.
    MidCall,
}

impl VideoClose {
    fn limit(self) -> Duration {
        match self {
            Self::Pause => PAUSE_LIMIT,
            Self::Stop => video_capture::SEGMENT_CLOSE_LIMIT
                .saturating_add(Duration::from_secs(1))
                .min(STOP_LIMIT),
            Self::AudioFailed => AFTER_AUDIO_FAILURE_LIMIT,
            Self::MidCall => MID_CALL_CLOSE_LIMIT,
        }
    }
}

/// Proof that the video process got its `stop`, so `close_video` only waits. Only
/// `ask_video_to_stop` makes one.
#[must_use = "close_video takes the proof; a dropped one leaves the process to a second stop"]
pub(crate) struct VideoStopSent(());

impl CallRun {
    /// The audio helper has its `start` for `segment`. Video starts beside it when the call's
    /// window is known. The restart count spans the call: only a steady run resets it, so a
    /// video process that always fails gives up once, not at every audio segment.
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
        match &mut self.video.state {
            VideoState::Off => self.start_video(),
            VideoState::Live { helper, .. } => {
                if let Err(error) = helper.send(&VideoCommand::Window { window_hint }) {
                    tracing::warn!(exception.message = %error, "the video helper took no window");
                }
            }
            // A restart takes the latest window when it is due; a failed process waits for the
            // next audio segment.
            VideoState::Restarting { .. } | VideoState::Failed => {}
        }
    }

    /// Starts a due restart, and fails a live process that stopped making progress.
    pub(crate) fn check_video_clock(&mut self, now: Instant) {
        match &self.video.state {
            VideoState::Restarting { due, .. } if now >= *due => self.start_video(),
            VideoState::Live {
                track, liveness, ..
            } if liveness.is_stuck(*track, now) => {
                tracing::warn!("video helper made no progress and is restarted");
                self.fail_video(VideoFailure::Restartable);
            }
            VideoState::Off
            | VideoState::Restarting { .. }
            | VideoState::Failed
            | VideoState::Live { .. } => {}
        }
    }

    /// Spawns the video process and sends its `start`, when a window is known, an audio segment
    /// is open and the state allows a start.
    fn start_video(&mut self) {
        let (CallWindow::Seen(window_hint), AudioSegment::Open { number }) =
            (self.video.window.clone(), self.video.audio_segment)
        else {
            return;
        };
        // `Failed` waits for the audio segment to close, which moves video to `Off`.
        match self.video.state {
            VideoState::Off | VideoState::Restarting { .. } => {}
            VideoState::Failed | VideoState::Live { .. } => return,
        }
        let helper_slot = self.helper_slot.clone();
        let spawned =
            helper_slot.spawn(HelperRole::Video, || self.spawn_video(number, window_hint));
        match spawned {
            SlotSpawn::Spawned(helper) => self.video_started(helper),
            SlotSpawn::Failed(error) => {
                tracing::warn!(exception.message = %error, "video helper did not start");
                let now = Instant::now();
                let (retry, due) = self.video.retry_after(VideoFailure::Restartable, now);
                self.end_video(VideoTrackEvent::StartFailed { retry }, due);
            }
            // The queued pause closes the audio segment, which leaves video off.
            SlotSpawn::Barred => {}
        }
    }

    fn video_started(&mut self, helper: Helper) {
        tracing::info!(process.pid = helper.pid(), "video helper spawned");
        if let Err(helper) = self.video.begin(helper) {
            helper.kill();
            self.helper_slot.note_gone(HelperRole::Video);
        }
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
            HelperRole::Video,
            &self.shared.helper_log_folders,
            &self.shared.stderr_log,
            &self.shared.host_gauges,
            move |output| {
                // The call thread is gone when the call ended.
                inputs.send(Input::Video { generation, output }).ok();
            },
        )?;
        let start = VideoCommand::Start {
            call_id: self.log_id.clone(),
            folder: self.folder.clone(),
            segment,
            audio_segment,
            platform: self.call_key.platform(),
            window_hint,
        };
        if let Err(error) = helper.send(&start) {
            helper.kill();
            return Err(error);
        }
        Ok(helper)
    }

    /// Takes one output of the video helper. A line of a closed helper is dropped.
    pub(crate) fn take_video_output(&mut self, generation: u32, output: HelperOutput) {
        if generation != self.video.generation {
            return;
        }
        match output {
            HelperOutput::Closed => self.fail_video(VideoFailure::Restartable),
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
        capture_protocol::log_video_report(&self.log_id, report);
        match report {
            VideoReport::Recording { .. } => self.note_first_frame(),
            VideoReport::Gap { .. } => self.video.note(VideoTrackEvent::FramesFlowing),
            VideoReport::StreamLost { .. } => {
                self.ask_recorder_dump(DumpedHelper::Video);
                self.video.note(VideoTrackEvent::StreamLost);
            }
            VideoReport::Heartbeat {
                segment,
                frames_encoded,
                frames_repeated,
                frames_output,
                fragments_written,
                ..
            } => {
                self.metrics
                    .take_video_frames(*segment, *frames_encoded, *frames_repeated);
                if let VideoState::Live { liveness, .. } = &mut self.video.state {
                    liveness.note_heartbeat(*frames_output, *fragments_written);
                }
            }
            VideoReport::Error { kind, .. } => {
                self.ask_recorder_dump(DumpedHelper::Video);
                if let Some(failure) = failure_of(*kind) {
                    self.fail_video(failure);
                }
            }
            VideoReport::Permission { service, state } => self.note_permission(*service, *state),
            VideoReport::WindowChanged { .. } | VideoReport::Stopped { .. } => {}
        }
    }

    fn note_first_frame(&mut self) {
        if let VideoState::Live {
            track: VideoTrack::Starting,
            liveness,
            ..
        } = &mut self.video.state
        {
            liveness.note_first_frame();
            self.video.backoff.note_recording(Instant::now());
        }
        self.video.note(VideoTrackEvent::FramesFlowing);
    }

    /// Ends a live video process that failed, and schedules its restart. The audio goes on.
    fn fail_video(&mut self, failure: VideoFailure) {
        let now = Instant::now();
        let (retry, due) = self.video.retry_after(failure, now);
        let Some(helper) = self.end_video(VideoTrackEvent::HelperFailed { retry }, due) else {
            return;
        };
        self.dump_own_recorder(telemetry::DumpReason::HelperFailed);
        self.video.generation += 1;
        // A failed process has no segment to stop, so it hears no second stop.
        let exit = helper.wait_closed(now + FAILED_CLOSE_LIMIT);
        self.helper_slot.note_gone(HelperRole::Video);
        match exit {
            HelperExit::Clean => {}
            HelperExit::Forced => self.repair_video(),
        }
    }

    /// Ends the video process's state as `VideoRun::end` does, and tells the app the first time
    /// video moves to `Failed` in this call: no frame is recorded until the next audio segment.
    fn end_video(&mut self, event: VideoTrackEvent, due: Instant) -> Option<Helper> {
        let was_failed = matches!(self.video.state, VideoState::Failed);
        let helper = self.video.end(event, due);
        if !was_failed && matches!(self.video.state, VideoState::Failed) {
            self.note_once(OncePerCall::VideoFailed);
        }
        helper
    }

    /// Sends the video process its stop and returns at once, so it closes its segment while the
    /// audio helper closes. `close_video` takes the proof and waits.
    pub(crate) fn ask_video_to_stop(&mut self) -> VideoStopSent {
        if let VideoState::Live { helper, .. } = &mut self.video.state
            && let Err(error) = helper.send(&VideoCommand::Stop)
        {
            tracing::debug!(exception.message = %error, "the video helper took no stop");
        }
        VideoStopSent(())
    }

    /// Closes the video process, if one runs, by `close`'s limit counted from `began`. The
    /// process already has its stop. When this returns no process writes frames.
    pub(crate) fn close_video(&mut self, _stop: VideoStopSent, close: VideoClose, began: Instant) {
        self.video.audio_segment = AudioSegment::Closed;
        // Lines the closed helper already queued are stale.
        self.video.generation += 1;
        let Some(helper) = self.video.end(VideoTrackEvent::Stopped, began) else {
            return;
        };
        let exit = helper.wait_closed(began + close.limit());
        self.helper_slot.note_gone(HelperRole::Video);
        match exit {
            HelperExit::Clean => {}
            HelperExit::Forced => self.repair_video(),
        }
    }

    /// A killed video process leaves an open segment, which repair closes.
    fn repair_video(&self) {
        if let Err(error) = video_capture::repair_folder(&self.folder) {
            tracing::warn!(exception.message = %error, "call folder video repair failed");
        }
    }
}

/// How a reported error ends the process, or `None` when the process goes on.
const fn failure_of(kind: VideoErrorKind) -> Option<VideoFailure> {
    match kind {
        VideoErrorKind::SegmentStartFailed
        | VideoErrorKind::EncoderFailed
        | VideoErrorKind::WriteFailed
        | VideoErrorKind::StreamRebuildLimit
        | VideoErrorKind::StreamStopTimedOut => Some(VideoFailure::Restartable),
        VideoErrorKind::PermissionDenied | VideoErrorKind::StoppedByUser => {
            Some(VideoFailure::Final)
        }
        VideoErrorKind::BadCommand
        | VideoErrorKind::CheckpointFailed
        | VideoErrorKind::SegmentCloseFailed => None,
    }
}
