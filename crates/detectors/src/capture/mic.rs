//! The mic: its permission, its stream, and its samples.

use jiff::{SignedDuration, Timestamp};

use super::stem_samples::{SamplesEvent, SilenceRule, StemSamples};
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::{Access, AudioSignal, CallSignal, PermissionReport, PermissionService, Stem};

/// Matches the helper's `MIC_ZERO_LIMIT`, after which it reads the mic permission.
const MIC_SILENCE: SilenceRule = SilenceRule {
    limit: SignedDuration::from_secs(10),
    speech_needed_s: 0.0,
};

/// The mic permission and stream state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MicState {
    permission: Access,
    stream: MicStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicStream {
    Recording,
    /// The stream stopped and no replacement records yet.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicEvent {
    Permission(Access),
    Lost,
    Recording,
}

/// | From | Event | To |
/// |---|---|---|
/// | any | permission report `access` | permission `access` |
/// | any | `Lost` | stream `Lost` |
/// | any | `Recording` | stream `Recording` |
impl MicState {
    fn step(self, event: MicEvent) -> Self {
        match event {
            MicEvent::Permission(permission) => Self { permission, ..self },
            MicEvent::Lost => Self {
                stream: MicStream::Lost,
                ..self
            },
            MicEvent::Recording => Self {
                stream: MicStream::Recording,
                ..self
            },
        }
    }
}

pub(crate) struct Mic {
    state: MicState,
    samples: StemSamples,
}

impl Mic {
    pub(crate) fn new() -> Self {
        Self {
            state: MicState {
                permission: Access::NotRefused,
                stream: MicStream::Recording,
            },
            samples: StemSamples::Sounding,
        }
    }

    fn take_audio(&mut self, audio: &AudioSignal, at: Timestamp, context: &CallContext<'_>) {
        match audio {
            AudioSignal::Level(level) => {
                let event = SamplesEvent::Level {
                    peak_dbfs: level.mic_peak_dbfs,
                    speech_s: level.speech_s,
                    at,
                    rule: MIC_SILENCE,
                };
                self.samples = self.samples.step(event, context);
            }
            AudioSignal::Permission(PermissionReport {
                service: PermissionService::Microphone,
                access,
            }) => {
                self.state = self.state.step(MicEvent::Permission(*access));
            }
            AudioSignal::StreamLost {
                stem: Stem::Mic, ..
            }
            | AudioSignal::MicUnavailable => self.state = self.state.step(MicEvent::Lost),
            AudioSignal::DeviceChanged(Stem::Mic) | AudioSignal::Recording(Stem::Mic) => {
                self.state = self.state.step(MicEvent::Recording);
                self.samples = self.samples.step(SamplesEvent::Restarted, context);
            }
            // Level lines stop over a sleep; the stream after it is a new one.
            AudioSignal::Slept => {
                self.samples = self.samples.step(SamplesEvent::Restarted, context);
            }
            AudioSignal::Permission(PermissionReport {
                service: PermissionService::AudioCapture | PermissionService::ScreenRecording,
                ..
            })
            | AudioSignal::StreamLost {
                stem: Stem::Remote, ..
            }
            | AudioSignal::DeviceChanged(Stem::Remote)
            | AudioSignal::Recording(Stem::Remote)
            | AudioSignal::Woke
            | AudioSignal::HelperDown { .. }
            | AudioSignal::HelperBack(_) => {}
        }
    }
}

impl Detector for Mic {
    fn kind(&self) -> DetectorKind {
        DetectorKind::Mic
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, context: &CallContext<'_>) {
        match signal {
            CallSignal::Audio(audio) => self.take_audio(audio, at, context),
            CallSignal::Moment(_)
            | CallSignal::Captions(_)
            | CallSignal::Meet(_)
            | CallSignal::Huddle(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => {}
        }
    }

    fn advance(&mut self, _at: Timestamp) {}

    fn next_deadline(&self, _context: &CallContext<'_>) -> Option<Timestamp> {
        None
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        if context.is_capture_paused() {
            None
        } else if self.state.permission == Access::Refused {
            Some(Problem::MicPermissionRefused)
        } else if self.state.stream == MicStream::Lost {
            Some(Problem::MicLost)
        } else if self.samples.is_over_limit() {
            Some(Problem::MicDigitalSilence)
        } else {
            None
        }
    }
}
