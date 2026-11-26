//! A call's problems over time: what the verdict reads.

use jiff::Timestamp;

use super::watch::Change;
use crate::detector::DetectorKind;
use crate::problem::Problem;

/// A call's kept problem spans. Past this, a new span replaces the shortest closed one, so a
/// device that flapped early cannot hide the long outage after it.
const KEPT_SPANS: usize = 64;

/// Whether the user was told of a span's problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanNotice {
    Unnoticed,
    Noticed { at: Timestamp },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanEnd {
    /// The problem lasts.
    Open,
    Cleared {
        at: Timestamp,
    },
}

/// One problem from its raise to its clear.
#[derive(Debug, Clone, Copy)]
pub struct ProblemSpan {
    pub problem: Problem,
    pub detector: DetectorKind,
    pub raised_at: Timestamp,
    pub notice: SpanNotice,
    pub end: SpanEnd,
}

impl ProblemSpan {
    #[must_use]
    pub fn is_noticed(&self) -> bool {
        match self.notice {
            SpanNotice::Unnoticed => false,
            SpanNotice::Noticed { .. } => true,
        }
    }

    /// When the span ends for the verdict: its clear, else `fallback`.
    pub(crate) fn end_or(&self, fallback: Timestamp) -> Timestamp {
        let end = match self.end {
            SpanEnd::Open => fallback,
            SpanEnd::Cleared { at } => at,
        };
        end.max(self.raised_at)
    }
}

/// The spans of one call, oldest first. A detector has at most one open span.
#[derive(Debug, Default)]
pub(crate) struct History {
    spans: Vec<ProblemSpan>,
}

impl History {
    pub(crate) fn spans(&self) -> &[ProblemSpan] {
        &self.spans
    }

    /// Records what `change` did to `detector`'s span at `at`.
    pub(crate) fn record(&mut self, detector: DetectorKind, change: Change, at: Timestamp) {
        match change {
            Change::Raised(problem) => self.open(problem, detector, at),
            Change::Changed { to, .. } => {
                self.close(detector, at);
                self.open(to, detector, at);
            }
            Change::Cleared(_) => self.close(detector, at),
        }
    }

    pub(crate) fn mark_noticed(&mut self, detector: DetectorKind, at: Timestamp) {
        if let Some(span) = self.open_span(detector) {
            span.notice = SpanNotice::Noticed { at };
        }
    }

    pub(crate) fn close_all(&mut self, at: Timestamp) {
        for span in &mut self.spans {
            if span.end == SpanEnd::Open {
                span.end = SpanEnd::Cleared { at };
            }
        }
    }

    // A full history evicts its shortest closed span. Each of a call's five detectors has at
    // most one open span, so a full history of 64 always holds a closed one.
    fn open(&mut self, problem: Problem, detector: DetectorKind, at: Timestamp) {
        if self.spans.len() >= KEPT_SPANS {
            let shortest_closed = self
                .spans
                .iter()
                .enumerate()
                .filter(|(_, span)| span.end != SpanEnd::Open)
                .min_by_key(|(_, span)| span.end_or(span.raised_at).duration_since(span.raised_at))
                .map(|(index, _)| index);
            if let Some(index) = shortest_closed {
                self.spans.remove(index);
            }
        }
        self.spans.push(ProblemSpan {
            problem,
            detector,
            raised_at: at,
            notice: SpanNotice::Unnoticed,
            end: SpanEnd::Open,
        });
    }

    fn close(&mut self, detector: DetectorKind, at: Timestamp) {
        if let Some(span) = self.open_span(detector) {
            span.end = SpanEnd::Cleared { at };
        }
    }

    fn open_span(&mut self, detector: DetectorKind) -> Option<&mut ProblemSpan> {
        self.spans
            .iter_mut()
            .rev()
            .find(|span| span.detector == detector && span.end == SpanEnd::Open)
    }
}
