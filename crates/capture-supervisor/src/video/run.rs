//! The video half of a `CallRun`: the process, its state, and the work each transition names.

use std::time::{Duration, Instant};

use capture_protocol::{VideoCommand, VideoErrorKind, VideoReport, WindowHint};

use super::watch::VideoLiveness;
use super::{VideoRetry, VideoTrack, VideoTrackEvent, video_step};
use crate::helper::{Helper, HelperExit, HelperOutput, VIDEO_SUBCOMMAND};
use crate::helper_slot::{HelperRole, SlotSpawn};
use crate::restart_backoff::{Restart, RestartBackoff};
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
pub(crate) struct VideoStopSent(());

/// Why a live video process ended without a close.
#[derive(Debug, Clone, Copy)]
enum VideoFailure {
    /// A restart may mend it: an exit, a hang or an error of the stream, encoder or disk.
    Restartable,
    /// The user or macOS refused the capture. A restart would fail the same way.
    Final,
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

/// The video state with what each state owns: the process lives in the three live states only.
enum VideoState {
    Off,
    Restarting {
        attempt: u8,
        due: Instant,
    },
    Failed,
    Live {
        track: VideoTrack,
        helper: Helper,
        liveness: VideoLiveness,
    },
}

impl VideoState {
    const fn track(&self) -> VideoTrack {
        match self {
            Self::Off => VideoTrack::Off,
            Self::Restarting { attempt, .. } => VideoTrack::Restarting { attempt: *attempt },
            Self::Failed => VideoTrack::Failed,
            Self::Live { track, .. } => *track,
        }
    }
}

pub(crate) struct VideoRun {
    state: VideoState,
    /// Counts video helpers, so a line of a closed one is dropped.
    generation: u32,
    window: CallWindow,
    audio_segment: AudioSegment,
    backoff: RestartBackoff,
}

impl VideoRun {
    pub(crate) fn new() -> Self {
        Self {
            state: VideoState::Off,
            generation: 0,
            window: CallWindow::Unseen,
            audio_segment: AudioSegment::Closed,
            backoff: RestartBackoff::default(),
        }
    }

    /// Checks `event` against the table. A refused event is logged and changes nothing.
    fn check(&self, event: VideoTrackEvent) -> Option<VideoTrack> {
        let from = self.state.track();
        if let Ok(next) = video_step(from, event) {
            log_video_moved(from, next, event);
            Some(next)
        } else {
            log_video_refused(from, event);
            None
        }
    }

    /// A live process starts: the state takes the helper.
    fn begin(&mut self, helper: Helper) -> Result<(), Helper> {
        if self.check(VideoTrackEvent::StartSent).is_none() {
            return Err(helper);
        }
        self.state = VideoState::Live {
            track: VideoTrack::Starting,
            helper,
            liveness: VideoLiveness::new(Instant::now()),
        };
        Ok(())
    }

    /// Moves a live process to another live state.
    fn note(&mut self, event: VideoTrackEvent) {
        let Some(next) = self.check(event) else {
            return;
        };
        if let VideoState::Live { track, .. } = &mut self.state {
            *track = next;
        }
    }

    /// Moves to a state with no process and hands back the process, if one ran. `due` is when a
    /// `Restarting` state starts the next one.
    fn end(&mut self, event: VideoTrackEvent, due: Instant) -> Option<Helper> {
        let next = self.check(event)?;
        let after = match next {
            VideoTrack::Restarting { attempt } => VideoState::Restarting { attempt, due },
            VideoTrack::Failed => VideoState::Failed,
            VideoTrack::Off
            | VideoTrack::Starting
            | VideoTrack::Recording
            | VideoTrack::Stalled => VideoState::Off,
        };
        match std::mem::replace(&mut self.state, after) {
            VideoState::Live { helper, .. } => Some(helper),
            VideoState::Off | VideoState::Restarting { .. } | VideoState::Failed => None,
        }
    }

    /// The retry a failure gets, and when it is due.
    fn retry_after(&mut self, failure: VideoFailure, now: Instant) -> (VideoRetry, Instant) {
        match failure {
            VideoFailure::Final => (VideoRetry::GiveUp, now),
            VideoFailure::Restartable => match self.backoff.note_failure(now) {
                Restart::After { delay, attempt } => (VideoRetry::After { attempt }, now + delay),
                Restart::GiveUp => (VideoRetry::GiveUp, now),
            },
        }
    }
}

impl CallRun {
    /// The audio helper has its `start` for `segment`. Video starts beside it when the call's
    /// window is known. A new audio segment gives video a fresh restart count.
    pub(crate) fn audio_segment_opened(&mut self, segment: u32) {
        self.video.audio_segment = AudioSegment::Open { number: segment };
        self.video.backoff = RestartBackoff::default();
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
                self.video.end(VideoTrackEvent::StartFailed { retry }, due);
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
        capture_protocol::log_video_report(self.call_key.as_str(), report);
        match report {
            VideoReport::Recording { .. } => self.note_first_frame(),
            VideoReport::Gap { .. } => self.video.note(VideoTrackEvent::FramesFlowing),
            VideoReport::StreamLost { .. } => self.video.note(VideoTrackEvent::StreamLost),
            VideoReport::Heartbeat {
                frames_output,
                fragments_written,
                ..
            } => {
                if let VideoState::Live { liveness, .. } = &mut self.video.state {
                    liveness.note_heartbeat(*frames_output, *fragments_written);
                }
            }
            VideoReport::Error { kind, .. } => {
                if let Some(failure) = failure_of(*kind) {
                    self.fail_video(failure);
                }
            }
            VideoReport::WindowChanged { .. }
            | VideoReport::Permission { .. }
            | VideoReport::Stopped { .. } => {}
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
        let Some(helper) = self.video.end(VideoTrackEvent::HelperFailed { retry }, due) else {
            return;
        };
        self.video.generation += 1;
        // A failed process has no segment to stop, so it hears no second stop.
        let exit = helper.wait_closed(now + FAILED_CLOSE_LIMIT);
        self.helper_slot.note_gone(HelperRole::Video);
        match exit {
            HelperExit::Clean => {}
            HelperExit::Forced => self.repair_video(),
        }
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

fn log_video_moved(from: VideoTrack, to: VideoTrack, event: VideoTrackEvent) {
    if from != to {
        tracing::info!(
            lifecycle.name = "video_track",
            lifecycle.from = from.name(),
            lifecycle.to = to.name(),
            event.name = event.name(),
            "video track moved"
        );
    }
}

fn log_video_refused(from: VideoTrack, event: VideoTrackEvent) {
    tracing::warn!(
        lifecycle.name = "video_track",
        lifecycle.from = from.name(),
        event.name = event.name(),
        "video track refused an event"
    );
}
