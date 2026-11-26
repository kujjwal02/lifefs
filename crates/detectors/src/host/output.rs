//! What the host hands out: edges, notices and a call's snapshot.

use jiff::Timestamp;

use super::history::ProblemSpan;
use super::notices::Notice;
use super::phase::CallPhase;
use super::watch::Change;
use crate::captions::{CaptionFlow, CaptionSourceReport, HuddleHealthReport};
use crate::context::CallPlatform;
use crate::detector::DetectorKind;
use crate::ids::{CallLogId, TraceKey};
use crate::problem::Problem;
use crate::signal::RefusedLine;

/// What changed a verdict: a line's name, or `deadline` for a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    pub line: &'static str,
    pub at: Timestamp,
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub call: TraceKey,
    pub call_id: Option<CallLogId>,
    pub platform: Option<CallPlatform>,
    /// When the host saw the change. A problem a detector dates earlier, as an audio outage
    /// that began before the supervisor reported it, has its span raised at that earlier time.
    pub at: Timestamp,
    pub detector: DetectorKind,
    pub change: Change,
    pub evidence: Evidence,
}

#[derive(Debug, Clone)]
pub struct CallNotice {
    pub call: TraceKey,
    pub call_id: Option<CallLogId>,
    pub platform: Option<CallPlatform>,
    pub at: Timestamp,
    pub notice: Notice,
}

/// What one feed changed, oldest first.
#[derive(Debug, Default)]
pub struct HostOutput {
    pub edges: Vec<Edge>,
    pub notices: Vec<CallNotice>,
    /// Detector lines of the feed with a field the detectors cannot read. They changed
    /// nothing.
    pub refused_lines: Vec<RefusedLine>,
}

/// A call's state as its caption detector sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionState {
    /// The call is open and no caption has arrived yet.
    Waiting,
    /// A caption arrived, and no caption problem is in view.
    Recording,
    Problem(Problem),
    /// The user stopped recording the call.
    Stopped,
}

#[derive(Debug, Clone)]
pub struct CallSnapshot {
    pub call_id: Option<CallLogId>,
    pub platform: Option<CallPlatform>,
    pub opened_at: Timestamp,
    pub phase: CallPhase,
    pub caption_state: CaptionState,
    pub caption_count: u64,
    pub caption_flow: CaptionFlow,
    pub caption_source: CaptionSourceReport,
    pub huddle_health: HuddleHealthReport,
    /// Capture problems in view, lowest layer first.
    pub capture_problems: Vec<OpenProblem>,
    pub history: Vec<ProblemSpan>,
}

/// A problem in view, and when its detector's outage began.
#[derive(Debug, Clone, Copy)]
pub struct OpenProblem {
    pub problem: Problem,
    pub since: Timestamp,
}
