//! A Slack huddle's caption rules, over the huddle reader's health verdicts.

use jiff::Timestamp;

use super::SILENCE_LIMIT;
use crate::context::CallContext;
use crate::detector::{Detector, DetectorKind};
use crate::problem::Problem;
use crate::signal::CallSignal;

/// The huddle reader's verdict on the window, from `huddle.health`.
pub use lifefs_huddle_captions::HuddleHealth;

/// What the huddle reader said of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleHealthReport {
    /// The reader gave no verdict yet.
    Unjudged,
    Judged(HuddleHealth),
}

pub(crate) struct HuddleCaptions {
    pub(crate) health: HuddleHealthReport,
    now: Timestamp,
}

impl HuddleCaptions {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            health: HuddleHealthReport::Unjudged,
            now: opened_at,
        }
    }
}

impl Detector for HuddleCaptions {
    fn kind(&self) -> DetectorKind {
        DetectorKind::HuddleCaptions
    }

    fn take(&mut self, signal: &CallSignal, at: Timestamp, _context: &CallContext<'_>) {
        self.now = self.now.max(at);
        match signal {
            CallSignal::Huddle(health) => self.health = HuddleHealthReport::Judged(*health),
            CallSignal::Captions(_)
            | CallSignal::Moment(_)
            | CallSignal::Meet(_)
            | CallSignal::Audio(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => {}
        }
    }

    fn advance(&mut self, at: Timestamp) {
        self.now = self.now.max(at);
    }

    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp> {
        if context.is_stopped_by_user() {
            return None;
        }
        match self.health {
            HuddleHealthReport::Judged(HuddleHealth::CaptionsOff | HuddleHealth::Broken) => None,
            HuddleHealthReport::Judged(
                HuddleHealth::Healthy | HuddleHealth::Degraded | HuddleHealth::Untested,
            )
            | HuddleHealthReport::Unjudged => {
                context
                    .captions
                    .next_quiet_deadline(&[SILENCE_LIMIT], self.now, context)
            }
        }
    }

    fn problem(&self, context: &CallContext<'_>) -> Option<Problem> {
        if context.is_stopped_by_user() {
            return None;
        }
        let is_silent = context.elapsed(context.captions.quiet_since(), self.now) >= SILENCE_LIMIT;
        match self.health {
            HuddleHealthReport::Judged(HuddleHealth::CaptionsOff) => {
                Some(Problem::HuddleCaptionsOff)
            }
            HuddleHealthReport::Judged(HuddleHealth::Broken) => {
                Some(Problem::HuddleCaptionsUnreadable)
            }
            HuddleHealthReport::Judged(HuddleHealth::Healthy | HuddleHealth::Degraded) => {
                is_silent.then_some(Problem::CaptionsSilent)
            }
            // The reader cannot tell whether captions are on.
            HuddleHealthReport::Judged(HuddleHealth::Untested) | HuddleHealthReport::Unjudged => {
                is_silent.then_some(Problem::NoCaptions)
            }
        }
    }
}
