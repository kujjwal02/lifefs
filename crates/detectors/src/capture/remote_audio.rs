//! The call's sound: the tap's permission, its stream, and its samples.

use jiff::{SignedDuration, Timestamp};

use super::stem_samples::{SamplesEvent, SilenceRule, StemSamples};
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::{
    Access, AudioSignal, CallSignal, PermissionReport, PermissionService, Rebuild, Stem,
};

/// Matches the helper's `REMOTE_ZERO_LIMIT`. Remote silence counts only when the user spoke
/// 10 s in it: in a call where nobody talks, a silent tap is right.
const REMOTE_SILENCE: SilenceRule = SilenceRule {
    limit: SignedDuration::from_mins(1),
    speech_needed_s: 10.0,
};
/// A routine tap rebuild (a rate or format change on every output switch) is a problem only
/// when the new tap does not record within this long.
const ROUTINE_REBUILD_LIMIT: SignedDuration = SignedDuration::from_secs(5);

/// The process tap.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Recording` | `Lost` at `t`, cause `c` | `Lost { since: t, cause: c }` |
/// | `Lost { cause: Routine }` | `Lost`, routine | `Lost`, unchanged |
/// | `Lost` | `Lost`, any other pair | `Lost { cause: Fault }`, `since` kept |
/// | any | `Recovered`: the remote stem records or changed device | `Recording` |
#[derive(Debug, Clone, Copy)]
enum Tap {
    Recording,
    Lost { since: Timestamp, cause: Rebuild },
}

#[derive(Debug, Clone, Copy)]
enum TapEvent {
    Lost { rebuild: Rebuild, at: Timestamp },
    Recovered,
}

impl Tap {
    /// The tap after `event`. Pure.
    fn step(self, event: TapEvent) -> Self {
        match (self, event) {
            (Self::Recording | Self::Lost { .. }, TapEvent::Recovered) => Self::Recording,
            (Self::Recording, TapEvent::Lost { rebuild, at }) => Self::Lost {
                since: at,
                cause: rebuild,
            },
            (
                Self::Lost {
                    since,
                    cause: Rebuild::Routine,
                },
                TapEvent::Lost {
                    rebuild: Rebuild::Routine,
                    ..
                },
            ) => Self::Lost {
                since,
                cause: Rebuild::Routine,
            },
            // A routine rebuild inside a loss does not make the loss routine.
            (
                Self::Lost { since, .. },
                TapEvent::Lost {
                    rebuild: Rebuild::Routine | Rebuild::Fault,
                    ..
                },
            ) => Self::Lost {
                since,
                cause: Rebuild::Fault,
            },
        }
    }
}

pub(crate) struct RemoteAudio {
    permission: Access,
    tap: Tap,
    samples: StemSamples,
    now: Timestamp,
}

impl RemoteAudio {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            permission: Access::NotRefused,
            tap: Tap::Recording,
            samples: StemSamples::Sounding,
            now: opened_at,
        }
    }

    fn take_audio(&mut self, audio: &AudioSignal, at: Timestamp, context: &CallContext<'_>) {
        match audio {
            AudioSignal::Level(level) => {
                let event = SamplesEvent::Level {
                    peak_dbfs: level.remote_peak_dbfs,
                    speech_s: level.speech_s,
                    at,
                    rule: REMOTE_SILENCE,
                };
                self.samples = self.samples.step(event, context);
            }
            AudioSignal::Permission(PermissionReport {
                service: PermissionService::AudioCapture,
                access,
            }) => self.permission = *access,
            AudioSignal::StreamLost {
                stem: Stem::Remote,
                rebuild,
            } => {
                self.tap = self.tap.step(TapEvent::Lost {
                    rebuild: *rebuild,
                    at: self.now,
                });
            }
            AudioSignal::DeviceChanged(Stem::Remote) | AudioSignal::Recording(Stem::Remote) => {
                self.tap = self.tap.step(TapEvent::Recovered);
                self.samples = self.samples.step(SamplesEvent::Restarted, context);
            }
            AudioSignal::Slept => {
                self.samples = self.samples.step(SamplesEvent::Restarted, context);
            }
            AudioSignal::Permission(PermissionReport {
                service: PermissionService::Microphone | PermissionService::ScreenRecording,
                ..
            })
            | AudioSignal::StreamLost {
                stem: Stem::Mic, ..
            }
            | AudioSignal::DeviceChanged(Stem::Mic)
            | AudioSignal::Recording(Stem::Mic)
            | AudioSignal::MicUnavailable
            | AudioSignal::Woke
            | AudioSignal::HelperDown { .. }
            | AudioSignal::HelperBack(_) => {}
        }
    }

    fn is_lost(&self, context: &CallContext<'_>) -> bool {
        match self.tap {
            Tap::Recording => false,
            Tap::Lost {
                cause: Rebuild::Fault,
                ..
            } => true,
            Tap::Lost {
                since,
                cause: Rebuild::Routine,
            } => context.elapsed(since, self.now) >= ROUTINE_REBUILD_LIMIT,
        }
    }
}

impl Detector for RemoteAudio {
    fn kind(&self) -> DetectorKind {
        DetectorKind::RemoteAudio
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, context: &CallContext<'_>) {
        self.now = self.now.max(at);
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

    fn advance(&mut self, at: Timestamp) {
        self.now = self.now.max(at);
    }

    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        match self.tap {
            Tap::Lost {
                since,
                cause: Rebuild::Routine,
            } => Some(context.deadline(since, ROUTINE_REBUILD_LIMIT)).filter(|at| *at > self.now),
            Tap::Recording
            | Tap::Lost {
                cause: Rebuild::Fault,
                ..
            } => None,
        }
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        if context.is_capture_paused() {
            None
        } else if self.permission == Access::Refused {
            Some(Problem::AudioCapturePermissionRefused)
        } else if self.is_lost(context) {
            Some(Problem::RemoteLost)
        } else if self.samples.is_over_limit() {
            Some(Problem::RemoteDigitalSilence)
        } else {
            None
        }
    }
}
