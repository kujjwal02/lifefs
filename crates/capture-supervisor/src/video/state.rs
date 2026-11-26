//! The video state of a call, with the process it owns, and the moves `video_step` allows.

use std::time::Instant;

use capture_protocol::WindowHint;

use super::watch::VideoLiveness;
use super::{VideoRetry, VideoTrack, VideoTrackEvent, video_step};
use crate::helper::Helper;
use crate::restart_backoff::{RestartBackoff, VideoRestart};

/// Why a live video process ended without a close.
#[derive(Debug, Clone, Copy)]
pub(super) enum VideoFailure {
    /// A restart may mend it: an exit, a hang or an error of the stream, encoder or disk.
    Restartable,
    /// The user or macOS refused the capture. A restart would fail the same way.
    Final,
}

/// The audio segment the video pairs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudioSegment {
    Closed,
    Open { number: u32 },
}

/// The window the huddle watcher last named for the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CallWindow {
    Unseen,
    Seen(WindowHint),
}

/// The video state with what each state owns: the process lives in the three live states only.
pub(super) enum VideoState {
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
    pub(super) state: VideoState,
    /// Counts video helpers, so a line of a closed one is dropped.
    pub(super) generation: u32,
    pub(super) window: CallWindow,
    pub(super) audio_segment: AudioSegment,
    pub(super) backoff: RestartBackoff,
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

    /// The running video process, if one runs.
    pub(crate) fn live_helper(&mut self) -> Option<&mut Helper> {
        match &mut self.state {
            VideoState::Live { helper, .. } => Some(helper),
            VideoState::Off | VideoState::Restarting { .. } | VideoState::Failed => None,
        }
    }

    /// Checks `event` against the table. A refused event is logged and changes nothing.
    pub(super) fn check(&self, event: VideoTrackEvent) -> Option<VideoTrack> {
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
    pub(super) fn begin(&mut self, helper: Helper) -> Result<(), Helper> {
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
    pub(super) fn note(&mut self, event: VideoTrackEvent) {
        let Some(next) = self.check(event) else {
            return;
        };
        if let VideoState::Live { track, .. } = &mut self.state {
            *track = next;
        }
    }

    /// Moves to a state with no process and hands back the process, if one ran. `due` is when a
    /// `Restarting` state starts the next one.
    pub(super) fn end(&mut self, event: VideoTrackEvent, due: Instant) -> Option<Helper> {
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
    pub(super) fn retry_after(
        &mut self,
        failure: VideoFailure,
        now: Instant,
    ) -> (VideoRetry, Instant) {
        match failure {
            VideoFailure::Final => (VideoRetry::GiveUp, now),
            VideoFailure::Restartable => match self.backoff.note_video_failure(now) {
                VideoRestart::After { delay, attempt } => {
                    (VideoRetry::After { attempt }, now + delay)
                }
                VideoRestart::GiveUp => (VideoRetry::GiveUp, now),
            },
        }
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
