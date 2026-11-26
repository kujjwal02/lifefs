//! The window video: its permission, its process and its stream.

use jiff::Timestamp;

use super::helper_run::{HelperRun, RunEvent};
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::{Access, CallSignal, PermissionReport, PermissionService, VideoSignal};

/// The video permission and stream state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VideoState {
    permission: Access,
    stream: VideoStream,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoStream {
    Flowing,
    /// The window stream stopped or stalled and the helper rebuilds it.
    Lost,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoEvent {
    Denied,
    Allowed,
    Recording,
    Lost,
    Restarted,
}

/// | From | Event | To |
/// |---|---|---|
/// | any | `Denied` | permission `Refused` |
/// | any | `Allowed` | permission `NotRefused` |
/// | any | `Recording` | permission `NotRefused`, stream `Flowing` |
/// | any | `Lost` | stream `Lost` |
/// | any | `Restarted` | stream `Flowing` |
impl VideoState {
    fn step(self, event: VideoEvent) -> Self {
        match event {
            VideoEvent::Denied => Self {
                permission: Access::Refused,
                ..self
            },
            VideoEvent::Allowed => Self {
                permission: Access::NotRefused,
                ..self
            },
            VideoEvent::Recording => Self {
                permission: Access::NotRefused,
                stream: VideoStream::Flowing,
            },
            VideoEvent::Lost => Self {
                stream: VideoStream::Lost,
                ..self
            },
            VideoEvent::Restarted => Self {
                stream: VideoStream::Flowing,
                ..self
            },
        }
    }
}

pub(crate) struct Video {
    state: VideoState,
    run: HelperRun,
    now: Timestamp,
}

impl Video {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            state: VideoState {
                permission: Access::NotRefused,
                stream: VideoStream::Flowing,
            },
            run: HelperRun::Running,
            now: opened_at,
        }
    }

    fn take_video(&mut self, video: VideoSignal) {
        match video {
            // A refusal ends at the next recording, not at a permission check.
            VideoSignal::PermissionDenied
            | VideoSignal::Permission(PermissionReport {
                service: PermissionService::ScreenRecording,
                access: Access::Refused,
            }) => self.state = self.state.step(VideoEvent::Denied),
            VideoSignal::HelperFailed(restarts) => {
                self.run = self.run.step(RunEvent::Failed(restarts));
            }
            VideoSignal::StreamLost => self.state = self.state.step(VideoEvent::Lost),
            VideoSignal::StreamRestarted => self.state = self.state.step(VideoEvent::Restarted),
            VideoSignal::Recording => {
                self.state = self.state.step(VideoEvent::Recording);
                self.run = self.run.step(RunEvent::Recorded { at: self.now });
            }
            VideoSignal::Permission(PermissionReport {
                service: PermissionService::ScreenRecording,
                access: Access::NotRefused,
            }) => self.state = self.state.step(VideoEvent::Allowed),
            VideoSignal::Permission(PermissionReport {
                service: PermissionService::Microphone | PermissionService::AudioCapture,
                ..
            }) => {}
        }
    }
}

impl Detector for Video {
    fn kind(&self) -> DetectorKind {
        DetectorKind::Video
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, _context: &CallContext<'_>) {
        self.now = self.now.max(at);
        match signal {
            CallSignal::Video(video) => self.take_video(*video),
            CallSignal::Moment(_)
            | CallSignal::Captions(_)
            | CallSignal::Meet(_)
            | CallSignal::Huddle(_)
            | CallSignal::Audio(_)
            | CallSignal::ClockOnly => {}
        }
    }

    fn advance(&mut self, at: Timestamp) {
        self.now = self.now.max(at);
    }

    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        self.run
            .steady_deadline(context)
            .filter(|at| *at > self.now)
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        if context.is_capture_paused() {
            None
        } else if self.state.permission == Access::Refused {
            Some(Problem::ScreenRecordingRefused)
        } else if self.run.is_down(self.now, context) {
            Some(Problem::VideoHelperDown)
        } else if self.state.stream == VideoStream::Lost {
            Some(Problem::VideoStreamLost)
        } else {
            None
        }
    }
}
