//! The call's window video: one `lifefs-capture video` process beside the audio helper.
//!
//! Video follows the audio. It starts when an audio segment is open and the huddle watcher has
//! named the call's window. It closes whenever the audio segment closes: at a pause, a stop, a
//! sleep, a rotation and an audio failure, so no process writes frames while the call is paused.
//! A failed video process restarts on its own backoff table, beside the same audio segment, and
//! gives up within that segment when the table runs out.

mod run;
mod state;
mod watch;

pub(crate) use run::VideoClose;
pub(crate) use state::VideoRun;

use VideoTrack as S;
use VideoTrackEvent as E;

/// Where the window video of one call stands.
///
/// A video process exists only in `Starting`, `Recording` and `Stalled`.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Off`, `Restarting` | `StartSent` | `Starting` |
/// | `Off`, `Restarting` | `StartFailed { retry }` | `Restarting` or `Failed` |
/// | `Starting`, `Recording`, `Stalled` | `FramesFlowing` | `Recording` |
/// | `Starting`, `Recording`, `Stalled` | `StreamLost` | `Stalled` |
/// | `Starting`, `Recording`, `Stalled` | `HelperFailed { retry }` | `Restarting` or `Failed` |
/// | any | `Stopped` | `Off` |
///
/// `retry` is `After { attempt }` for `Restarting { attempt }` and `GiveUp` for `Failed`. Every
/// other pair is an error and leaves the state as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoTrack {
    /// No video process. The call has no window yet, or its audio is not recording.
    Off,
    /// The process was told to start a segment and has encoded no frame yet.
    Starting,
    /// Frames reach the segment.
    Recording,
    /// The capture stream stopped and the process rebuilds it.
    Stalled,
    /// The process failed. The next one starts when the delay of `attempt` has passed.
    Restarting { attempt: u8 },
    /// The process failed in a way a restart does not mend, or too often. Video stays off until
    /// the audio segment closes and moves it to `Off`.
    Failed,
}

/// Whether a failed video process gets another try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoRetry {
    /// Start again after the delay of `attempt`, from 1.
    After { attempt: u8 },
    /// No restart within this audio segment.
    GiveUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoTrackEvent {
    /// The process runs and has its `start` command.
    StartSent,
    /// The process did not spawn or did not take `start`.
    StartFailed {
        retry: VideoRetry,
    },
    /// The segment's first frame was encoded, or a gap ended.
    FramesFlowing,
    StreamLost,
    /// The process exited, hung, or reported an error it does not recover from.
    HelperFailed {
        retry: VideoRetry,
    },
    /// The audio segment closed, so the video process was closed with it.
    Stopped,
}

impl VideoTrack {
    /// The name in logs.
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::Recording => "recording",
            Self::Stalled => "stalled",
            Self::Restarting { .. } => "restarting",
            Self::Failed => "failed",
        }
    }
}

impl VideoTrackEvent {
    /// The name in logs.
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::StartSent => "start_sent",
            Self::StartFailed { .. } => "start_failed",
            Self::FramesFlowing => "frames_flowing",
            Self::StreamLost => "stream_lost",
            Self::HelperFailed { .. } => "helper_failed",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("video in state {state:?} has no rule for event {event:?}")]
pub(crate) struct VideoTrackError {
    pub(crate) state: VideoTrack,
    pub(crate) event: VideoTrackEvent,
}

const fn after_failure(retry: VideoRetry) -> VideoTrack {
    match retry {
        VideoRetry::After { attempt } => S::Restarting { attempt },
        VideoRetry::GiveUp => S::Failed,
    }
}

/// The next state of the video track.
///
/// # Errors
///
/// Returns `VideoTrackError` when the state has no rule for the event.
pub(crate) const fn video_step(
    current: VideoTrack,
    event: VideoTrackEvent,
) -> Result<VideoTrack, VideoTrackError> {
    match (current, event) {
        (S::Off | S::Restarting { .. }, E::StartSent) => Ok(S::Starting),
        (S::Off | S::Restarting { .. }, E::StartFailed { retry })
        | (S::Starting | S::Recording | S::Stalled, E::HelperFailed { retry }) => {
            Ok(after_failure(retry))
        }
        (S::Starting | S::Recording | S::Stalled, E::FramesFlowing) => Ok(S::Recording),
        (S::Starting | S::Recording | S::Stalled, E::StreamLost) => Ok(S::Stalled),
        (
            S::Off | S::Starting | S::Recording | S::Stalled | S::Restarting { .. } | S::Failed,
            E::Stopped,
        ) => Ok(S::Off),
        (
            S::Starting | S::Recording | S::Stalled | S::Failed,
            E::StartSent | E::StartFailed { .. },
        )
        | (
            S::Off | S::Restarting { .. } | S::Failed,
            E::FramesFlowing | E::StreamLost | E::HelperFailed { .. },
        ) => Err(VideoTrackError {
            state: current,
            event,
        }),
    }
}
