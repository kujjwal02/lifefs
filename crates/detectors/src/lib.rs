//! The rules that decide whether a call records, over parsed telemetry lines only. A live owner
//! runs them on the lines its processes log; a replay runs them over saved lines, so both name
//! the same problems at the same times.
//!
//! [`Host::feed`] is the one entry. It reads each line once into a closed signal, gives it to
//! its call's detectors, steps the clock through their deadlines, and returns the changes of
//! each detector's problem as [`Edge`]s with the [`Notice`]s to show. [`verdict`] names the
//! layer that failed a call, from the history in its [`CallSnapshot`].
//!
//! The crate is portable: no Tauri, no OS calls and no clock of its own.

mod captions;
mod capture;
mod context;
mod detector;
mod host;
mod ids;
mod line_names;
mod problem;
pub mod problem_lines;
mod signal;
mod verdict;

pub use captions::{
    CaptionFlow, CaptionSource, CaptionSourceReport, HuddleHealth, HuddleHealthReport,
};
pub use context::CallPlatform;
pub use detector::DetectorKind;
pub use host::{
    CallNotice, CallPhase, CallSnapshot, CaptionState, Change, Edge, Evidence, Host, HostOutput,
    Notice, OpenProblem, ProblemSpan, SpanEnd, SpanNotice,
};
pub use ids::{CallLogId, TraceKey};
pub use line_names::is_detector_line;
pub use problem::{Layer, Problem};
pub use signal::{LineError, RefusedLine};
pub use verdict::{Verdict, VerdictPart, verdict};
