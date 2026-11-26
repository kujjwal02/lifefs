//! One rule set over one call's lines, and the name each rule set goes by.

use jiff::Timestamp;

use crate::context::CallContext;
use crate::problem::Problem;
use crate::signal::CallSignal;

/// One rule set over one call's lines. It owns its state; the host owns time and transitions.
pub(crate) trait Detector {
    fn kind(&self) -> DetectorKind;
    /// One signal of this call, from a line stamped `at`. Signals arrive in time order.
    fn take(&mut self, signal: &CallSignal, at: Timestamp, context: &CallContext<'_>);
    /// The clock moved to `at`. Time-based rules use it.
    fn advance(&mut self, at: Timestamp);
    /// The earliest time after the detector's clock at which `advance` could change
    /// `problem()`. `None`: only a line can.
    fn next_deadline(&self, context: &CallContext<'_>) -> Option<Timestamp>;
    /// The problem in view now.
    fn problem(&self, context: &CallContext<'_>) -> Option<Problem>;
    /// When the problem in view began, when the detector knows that better than the host's
    /// clock does. `None`: it began when the host first saw it.
    fn began_at(&self) -> Option<Timestamp> {
        None
    }
}

/// Which detector raised a problem.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum DetectorKind {
    MeetCaptions,
    HuddleCaptions,
    Mic,
    RemoteAudio,
    AudioHelper,
    Video,
}
