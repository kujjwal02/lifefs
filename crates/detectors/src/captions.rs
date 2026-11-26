//! The caption rules: whether a Meet call or a Slack huddle gets captions, and if not, why.

mod huddle;
mod meet;

use jiff::{SignedDuration, Timestamp};

use crate::context::CallContext;
use crate::signal::{CaptionArrival, CaptionReport};

pub(crate) use huddle::HuddleCaptions;
pub use huddle::{HuddleHealth, HuddleHealthReport};
pub(crate) use meet::{CaptionFrames, MeetCaptions, MeetCaptionsShown};
pub use meet::{CaptionSource, CaptionSourceReport};

/// With a cause in view, such as captions off, no caption for this long is a problem. The
/// extension needs a few seconds to turn captions on at call start.
const CAPTION_STALL: SignedDuration = SignedDuration::from_secs(20);
/// No caption for this long while captions are on is a problem by itself. People can be silent
/// for a minute, at the start of a call or during a screen share.
const SILENCE_LIMIT: SignedDuration = SignedDuration::from_mins(2);

/// Whether a call gets captions.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Silent` | `WaitAgain` | `Silent` |
/// | `Waiting`, `Recording` | `WaitAgain` | `Waiting`, `last_at` kept |
/// | `Silent`, `Waiting` | `Caption` at `t` | `Recording` with `last_at: t` |
/// | `Recording` | `Caption` at `t` | `Recording` with `last_at` the later of the two |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionFlow {
    /// No caption arrived yet.
    Silent,
    /// The call opened or resumed again and no caption arrived since. The latest one reached
    /// the app at `last_at`.
    Waiting { last_at: Timestamp },
    /// Captions arrive. The latest reached the app at `last_at`.
    Recording { last_at: Timestamp },
}

/// What moves a [`CaptionFlow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlowEvent {
    /// The call opened or resumed again and waits for a fresh caption.
    WaitAgain,
    /// A caption reached the app at `at`.
    Caption { at: Timestamp },
}

impl CaptionFlow {
    /// When the latest caption reached the app.
    #[must_use]
    pub fn last_at(self) -> Option<Timestamp> {
        match self {
            Self::Silent => None,
            Self::Waiting { last_at } | Self::Recording { last_at } => Some(last_at),
        }
    }

    /// The flow after `event`. Pure.
    pub(crate) fn step(self, event: FlowEvent) -> Self {
        match (self, event) {
            (Self::Silent, FlowEvent::WaitAgain) => Self::Silent,
            (Self::Waiting { last_at } | Self::Recording { last_at }, FlowEvent::WaitAgain) => {
                Self::Waiting { last_at }
            }
            (Self::Silent, FlowEvent::Caption { at }) => Self::Recording { last_at: at },
            (
                Self::Waiting { last_at } | Self::Recording { last_at },
                FlowEvent::Caption { at },
            ) => Self::Recording {
                last_at: last_at.max(at),
            },
        }
    }
}

/// The captions a call got, from its `call.captions` lines.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CaptionTally {
    pub(crate) count: u64,
    /// Since when the call waits for a caption: its open, its resume, or the user's resume.
    waiting_since: Timestamp,
    pub(crate) flow: CaptionFlow,
}

impl CaptionTally {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            count: 0,
            waiting_since: opened_at,
            flow: CaptionFlow::Silent,
        }
    }

    /// Whether a caption arrived since the call opened or resumed.
    pub(crate) fn has_caption_since_wait(&self) -> bool {
        self.flow
            .last_at()
            .is_some_and(|at| at >= self.waiting_since)
    }

    pub(crate) fn quiet_since(&self) -> Timestamp {
        self.flow
            .last_at()
            .map_or(self.waiting_since, |at| at.max(self.waiting_since))
    }

    pub(crate) fn wait_again(&mut self, at: Timestamp) {
        self.waiting_since = at;
        self.flow = self.flow.step(FlowEvent::WaitAgain);
    }

    /// Takes a `call.captions` line.
    pub(crate) fn take(&mut self, report: &CaptionReport) {
        if let Some(count) = report.count {
            self.count = self.count.max(count);
        }
        match report.arrival {
            CaptionArrival::Backlog => {}
            CaptionArrival::Live { at } => self.flow = self.flow.step(FlowEvent::Caption { at }),
        }
    }

    /// The earliest of `limits` after `now`, counted from the quiet start.
    pub(crate) fn next_quiet_deadline(
        &self,
        limits: &[SignedDuration],
        now: Timestamp,
        context: &CallContext<'_>,
    ) -> Option<Timestamp> {
        let since = self.quiet_since();
        limits
            .iter()
            .map(|limit| context.deadline(since, *limit))
            .find(|deadline| *deadline > now)
    }
}
