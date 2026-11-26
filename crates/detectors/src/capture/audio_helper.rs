//! The audio capture helper process: whether it runs, and whether it came back after a wake.

use jiff::{SignedDuration, Timestamp};

use super::audio_run::{AudioRun, AudioRunEvent};
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::{AudioSignal, CallSignal};

/// A wake with no new audio segment for this long is a problem. The supervisor answers a wake
/// with `start` within a second or two.
const RESUME_LIMIT: SignedDuration = SignedDuration::from_secs(20);

/// Whether the helper owes a segment after a wake.
///
/// | From | Event | To |
/// |---|---|---|
/// | any | `Woke` at `t` | `AwaitingSegment { woke_at: t }` |
/// | any | `SegmentOpened`, `Slept` | `Settled` |
#[derive(Debug, Clone, Copy)]
enum WakeWait {
    Settled,
    AwaitingSegment { woke_at: Timestamp },
}

#[derive(Debug, Clone, Copy)]
enum WakeEvent {
    Woke {
        at: Timestamp,
    },
    /// An audio segment opened, so the helper records again.
    SegmentOpened,
    Slept,
}

impl WakeWait {
    /// The wait after `event`. Pure.
    fn step(event: WakeEvent) -> Self {
        match event {
            WakeEvent::Woke { at } => Self::AwaitingSegment { woke_at: at },
            WakeEvent::SegmentOpened | WakeEvent::Slept => Self::Settled,
        }
    }
}

pub(crate) struct AudioHelper {
    run: AudioRun,
    wake: WakeWait,
    now: Timestamp,
}

impl AudioHelper {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            run: AudioRun::Running,
            wake: WakeWait::Settled,
            now: opened_at,
        }
    }

    fn take_audio(&mut self, audio: &AudioSignal) {
        match audio {
            AudioSignal::HelperDown { since } => {
                self.run = AudioRun::step(AudioRunEvent::Down { since: *since });
            }
            AudioSignal::HelperBack(end) => self.run = AudioRun::step(AudioRunEvent::Back(*end)),
            AudioSignal::Recording(_) => self.wake = WakeWait::step(WakeEvent::SegmentOpened),
            AudioSignal::Woke => self.wake = WakeWait::step(WakeEvent::Woke { at: self.now }),
            AudioSignal::Slept => self.wake = WakeWait::step(WakeEvent::Slept),
            AudioSignal::DeviceChanged(_)
            | AudioSignal::StreamLost { .. }
            | AudioSignal::MicUnavailable
            | AudioSignal::Permission(_)
            | AudioSignal::Level(_) => {}
        }
    }

    fn resume_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        match self.wake {
            WakeWait::Settled => None,
            WakeWait::AwaitingSegment { woke_at } => Some(context.deadline(woke_at, RESUME_LIMIT)),
        }
    }
}

impl Detector for AudioHelper {
    fn kind(&self) -> DetectorKind {
        DetectorKind::AudioHelper
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, _context: &CallContext<'_>) {
        self.now = self.now.max(at);
        match signal {
            CallSignal::Audio(audio) => self.take_audio(audio),
            CallSignal::Moment(
                crate::signal::CallMoment::RecordingStopped | crate::signal::CallMoment::Ended,
            ) => self.run = AudioRun::step(AudioRunEvent::Stopped),
            CallSignal::Moment(_)
            | CallSignal::Captions(_)
            | CallSignal::Meet(_)
            | CallSignal::Huddle(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => {}
        }
    }

    fn advance(&mut self, at: Timestamp) {
        self.now = self.now.max(at);
    }

    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        self.resume_deadline(context).filter(|at| *at > self.now)
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        let is_not_resumed = match self.wake {
            WakeWait::Settled => false,
            WakeWait::AwaitingSegment { woke_at } => {
                context.elapsed(woke_at, self.now) >= RESUME_LIMIT
            }
        };
        if context.is_capture_paused() {
            None
        } else if self.run.down_since().is_some() {
            Some(Problem::AudioHelperDown)
        } else if is_not_resumed {
            Some(Problem::AudioNotResumed)
        } else {
            None
        }
    }

    fn began_at(&self) -> Option<Timestamp> {
        self.run.down_since()
    }
}
