//! A call's state as the owner sees it.

use super::CallSlot;
use crate::captions::{CaptionSourceReport, HuddleHealthReport};
use crate::context::UserRecording;
use crate::host::output::{CallSnapshot, CaptionState, OpenProblem};
use crate::host::rules::CaptionRules;
use crate::host::watch::ProblemWatch;

impl CallSlot {
    pub(super) fn caption_state(&self) -> CaptionState {
        if self.facts.recording == UserRecording::StoppedByUser {
            return CaptionState::Stopped;
        }
        let watch = self
            .rules
            .captions
            .detector()
            .and_then(|detector| self.watches.get(&detector.kind()));
        let has_caption = self.captions.has_caption_since_wait();
        match watch {
            Some(ProblemWatch::Open(outage)) => CaptionState::Problem(outage.problem),
            Some(ProblemWatch::Clear) | None if has_caption => CaptionState::Recording,
            Some(ProblemWatch::Clear) | None => CaptionState::Waiting,
        }
    }

    pub(crate) fn snapshot(&self) -> CallSnapshot {
        let (caption_source, huddle_health) = match &self.rules.captions {
            CaptionRules::Meet(meet) => (meet.source, HuddleHealthReport::Unjudged),
            CaptionRules::Huddle(huddle) => (CaptionSourceReport::Unreported, huddle.health),
            CaptionRules::Unknown => (
                CaptionSourceReport::Unreported,
                HuddleHealthReport::Unjudged,
            ),
        };
        let mut capture_problems: Vec<OpenProblem> = self
            .watches
            .values()
            .filter_map(|watch| match watch {
                ProblemWatch::Open(outage) if outage.problem.layer().is_capture() => {
                    Some(OpenProblem {
                        problem: outage.problem,
                        since: outage.since,
                    })
                }
                ProblemWatch::Open(_) | ProblemWatch::Clear => None,
            })
            .collect();
        capture_problems.sort_by_key(|open| open.problem.layer());
        CallSnapshot {
            call_id: self.call_id.clone(),
            platform: self.rules.captions.platform(),
            opened_at: self.opened_at,
            phase: self.phase,
            caption_state: self.caption_state(),
            caption_count: self.captions.count,
            caption_flow: self.captions.flow,
            caption_source,
            huddle_health,
            capture_problems,
            history: self.history.spans().to_vec(),
        }
    }
}
