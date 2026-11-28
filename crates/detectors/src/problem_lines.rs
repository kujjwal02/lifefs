//! The lines a judge of calls logs about its verdicts: `call.problem`, `call.recovered` and
//! `call.problem_noticed`. Every owner of a host logs them here, so a replay compares the same
//! lines with its own edges.

use crate::context::CallPlatform;
use crate::host::{CallNotice, Change, Edge, Notice};
use crate::ids::CallLogId;
use crate::problem::Problem;

/// Logs one edge. A change logs the old problem's recovery, then the new problem. The edge's
/// platform, when known, is the `source.kind`.
pub fn log_edge(edge: &Edge) {
    let call_id = edge.call_id.as_ref().map(CallLogId::as_str);
    let platform = edge.platform.map(CallPlatform::code);
    match edge.change {
        Change::Raised(problem) => log_raised(problem, call_id, platform),
        Change::Changed { from, to } => {
            log_recovered(from, call_id, platform);
            log_raised(to, call_id, platform);
        }
        Change::Cleared(problem) => log_recovered(problem, call_id, platform),
    }
}

/// Logs a notice that tells the user of a problem. Other notices log nothing.
pub fn log_notice(notice: &CallNotice) {
    let problem = match notice.notice {
        Notice::CaptionTrouble(problem) | Notice::CaptureTrouble(problem) => problem,
        Notice::Recording
        | Notice::RecordingAgain
        | Notice::NoTranscript
        | Notice::CaptureBack(_) => return,
    };
    tracing::info!(
        event.name = "call.problem_noticed",
        call.id = notice.call_id.as_ref().map(CallLogId::as_str),
        source.kind = notice.platform.map(CallPlatform::code),
        error.type = problem.code(),
        "call problem notified"
    );
}

fn log_raised(problem: Problem, call_id: Option<&str>, platform: Option<&str>) {
    tracing::warn!(
        event.name = "call.problem",
        call.id = call_id,
        source.kind = platform,
        error.type = problem.code(),
        "call problem raised"
    );
}

fn log_recovered(problem: Problem, call_id: Option<&str>, platform: Option<&str>) {
    tracing::info!(
        event.name = "call.recovered",
        call.id = call_id,
        source.kind = platform,
        error.type = problem.code(),
        "call problem cleared"
    );
}
