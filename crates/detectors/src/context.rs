//! What every detector of a call reads besides its own lines: the call's facts, the global
//! facts, and the clock arithmetic that skips the time the host slept.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;

use crate::captions::CaptionTally;
use crate::signal::{AudioSignal, CallMoment, CallSignal};

/// The sleeps the host remembers. A rule counts from an outage's start or a caption's quiet
/// start, which can be hours old. 256 sleeps cover days of normal use, and losing an old span
/// only makes a limit pass sooner.
const KEPT_SUSPENDED_SPANS: usize = 256;

/// A call's platform, from the `source.kind` of its lines or from a platform's own line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPlatform {
    Meet,
    SlackHuddle,
}

impl CallPlatform {
    /// The platform a `SourceKind` code names. Other source kinds name none.
    pub(crate) fn of_source_kind(kind: SourceKind) -> Option<Self> {
        match kind {
            SourceKind::Meet => Some(Self::Meet),
            SourceKind::SlackHuddle => Some(Self::SlackHuddle),
            SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
        }
    }

    #[must_use]
    pub fn kind(self) -> SourceKind {
        match self {
            Self::Meet => SourceKind::Meet,
            Self::SlackHuddle => SourceKind::SlackHuddle,
        }
    }

    /// The platform's `SourceKind` code.
    #[must_use]
    pub fn code(self) -> &'static str {
        self.kind().into()
    }
}

/// Whether the user lets the call record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum UserRecording {
    #[default]
    On,
    /// "Stop recording this call" was chosen and "Resume recording" was not.
    StoppedByUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HostPower {
    #[default]
    Awake,
    /// The Mac went to sleep and no audio segment opened since, nor did it wake.
    Asleep,
}

/// What every detector of one call reads.
///
/// | Signal | Fact after |
/// |---|---|
/// | `call.recording_stopped` | `recording: StoppedByUser` |
/// | `call.recording_resumed` | `recording: On` |
/// | `capture.audio.sleep` | `power: Asleep` |
/// | `capture.audio.wake`, `capture.audio.recording` | `power: Awake` |
///
/// `FactEvent::of` maps a signal to its event; every other signal changes no fact.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CallFacts {
    pub(crate) recording: UserRecording,
    pub(crate) power: HostPower,
}

/// What changes a call's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactEvent {
    UserStopped,
    UserResumed,
    HostSlept,
    HostAwake,
}

impl FactEvent {
    /// The fact a signal changes. `None`: the signal changes no fact.
    pub(crate) fn of(signal: &CallSignal) -> Option<Self> {
        match signal {
            CallSignal::Moment(CallMoment::RecordingStopped) => Some(Self::UserStopped),
            CallSignal::Moment(CallMoment::RecordingResumed) => Some(Self::UserResumed),
            CallSignal::Audio(AudioSignal::Slept) => Some(Self::HostSlept),
            CallSignal::Audio(AudioSignal::Woke | AudioSignal::Recording(_)) => {
                Some(Self::HostAwake)
            }
            CallSignal::Moment(CallMoment::Started | CallMoment::Resumed | CallMoment::Ended)
            | CallSignal::Audio(
                AudioSignal::DeviceChanged(_)
                | AudioSignal::StreamLost { .. }
                | AudioSignal::MicUnavailable
                | AudioSignal::Permission(_)
                | AudioSignal::Level(_)
                | AudioSignal::HelperDown { .. }
                | AudioSignal::HelperBack(_),
            )
            | CallSignal::Captions(_)
            | CallSignal::Meet(_)
            | CallSignal::Huddle(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => None,
        }
    }
}

impl CallFacts {
    /// The facts after `event`. Pure.
    pub(crate) fn step(self, event: FactEvent) -> Self {
        match event {
            FactEvent::UserStopped => Self {
                recording: UserRecording::StoppedByUser,
                ..self
            },
            FactEvent::UserResumed => Self {
                recording: UserRecording::On,
                ..self
            },
            FactEvent::HostSlept => Self {
                power: HostPower::Asleep,
                ..self
            },
            FactEvent::HostAwake => Self {
                power: HostPower::Awake,
                ..self
            },
        }
    }
}

/// A span the host slept through, from a `host.suspended` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SuspendedSpan {
    pub(crate) start: Timestamp,
    pub(crate) end: Timestamp,
}

/// Whether any port of the lifefs extension is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ExtensionLink {
    /// Also the state before any line says so, so a disconnect in a bundle without
    /// `extension.connection` lines still notifies.
    #[default]
    Connected,
    Disconnected,
}

/// Facts that belong to no call.
#[derive(Debug, Clone, Default)]
pub(crate) struct GlobalContext {
    pub(crate) extension: ExtensionLink,
    /// Oldest first, at most `KEPT_SUSPENDED_SPANS`.
    suspended: Vec<SuspendedSpan>,
}

impl GlobalContext {
    /// Keeps the spans in start order, with no two overlapping or touching: `span` merges with
    /// every span it meets, so `elapsed` and `deadline` count a sleep once. The oldest span
    /// leaves once the list is full.
    pub(crate) fn learn_suspended(&mut self, span: SuspendedSpan) {
        let mut merged = span;
        self.suspended.retain(|known| {
            if known.end < merged.start || known.start > merged.end {
                true
            } else {
                merged.start = merged.start.min(known.start);
                merged.end = merged.end.max(known.end);
                false
            }
        });
        let index = self
            .suspended
            .partition_point(|known| known.start <= merged.start);
        self.suspended.insert(index, merged);
        if self.suspended.len() > KEPT_SUSPENDED_SPANS {
            self.suspended.remove(0);
        }
    }
}

/// The context a detector gets with each line and each clock step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallContext<'a> {
    pub(crate) facts: &'a CallFacts,
    pub(crate) global: &'a GlobalContext,
    /// The captions the call got. The slot keeps them whether or not the platform is known.
    pub(crate) captions: &'a CaptionTally,
}

impl CallContext<'_> {
    pub(crate) fn is_stopped_by_user(&self) -> bool {
        self.facts.recording == UserRecording::StoppedByUser
    }

    /// Whether the helpers record nothing on purpose: the user stopped the call or the Mac
    /// sleeps.
    pub(crate) fn is_capture_paused(&self) -> bool {
        self.is_stopped_by_user() || self.facts.power == HostPower::Asleep
    }

    /// The time from `since` to `now` the host was awake. A sleep must not count as a stalled
    /// call: macOS stops nothing else the user sees while the lid is shut.
    pub(crate) fn elapsed(&self, since: Timestamp, now: Timestamp) -> SignedDuration {
        let mut elapsed = now.duration_since(since);
        for span in &self.global.suspended {
            let start = span.start.max(since);
            let end = span.end.min(now);
            if end > start {
                elapsed -= end.duration_since(start);
            }
        }
        elapsed.max(SignedDuration::ZERO)
    }

    /// The first time at which `elapsed(since, time)` reaches `limit`.
    pub(crate) fn deadline(&self, since: Timestamp, limit: SignedDuration) -> Timestamp {
        let mut cursor = since;
        let mut remaining = limit;
        for span in &self.global.suspended {
            if span.end <= cursor {
                continue;
            }
            let awake_until_span = span.start.duration_since(cursor).max(SignedDuration::ZERO);
            if awake_until_span >= remaining {
                break;
            }
            remaining -= awake_until_span;
            cursor = span.end;
        }
        later(cursor, remaining)
    }
}

/// `at` moved on by `duration`, held at the end of time.
pub(crate) fn later(at: Timestamp, duration: SignedDuration) -> Timestamp {
    at.saturating_add(duration).unwrap_or(Timestamp::MAX)
}
