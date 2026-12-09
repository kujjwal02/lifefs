//! Routes lines to each call's detectors, steps the clock through their deadlines, and turns
//! changes of their problems into edges and notifications.

mod call;
mod history;
mod notices;
mod output;
mod phase;
mod rules;
mod watch;

use std::collections::{BTreeMap, VecDeque};

use jiff::Timestamp;
use telemetry::parsed::Line;

use crate::context::{GlobalContext, SuspendedSpan};
use crate::ids::TraceKey;
use crate::line_names::DEADLINE;
use crate::signal::{
    self, CallMoment, CallRef, CallSignal, DetectorLine, GlobalSignal, LineBody, RefusedLine,
};
use call::CallSlot;

pub use history::{ProblemSpan, SpanEnd, SpanNotice};
pub use notices::Notice;
pub use output::{CallNotice, CallSnapshot, CaptionState, Edge, Evidence, HostOutput, OpenProblem};
pub use phase::CallPhase;
pub use watch::Change;

/// The forgotten calls the host remembers. A late line for a call older than these would
/// open a slot again; the owner forgets that slot at its next sweep.
const KEPT_FORGOTTEN: usize = 256;

#[derive(Debug, Clone, Copy, Default)]
enum Clock {
    /// No line and no step yet.
    #[default]
    Unset,
    At(Timestamp),
}

impl Clock {
    fn time(self) -> Option<Timestamp> {
        match self {
            Self::Unset => None,
            Self::At(at) => Some(at),
        }
    }

    /// `at`, or the clock when it is later: the clock never runs back.
    fn no_earlier_than(self, at: Timestamp) -> Timestamp {
        self.time().map_or(at, |clock| clock.max(at))
    }
}

/// Every call's detectors, one clock, and what changed since the last feed.
#[derive(Default)]
pub struct Host {
    calls: BTreeMap<TraceKey, CallSlot>,
    /// Calls `forget` dropped, oldest first. A late line for one would open a slot that no
    /// `call.ended` closes.
    forgotten: VecDeque<TraceKey>,
    global: GlobalContext,
    clock: Clock,
    output: HostOutput,
}

impl Host {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes `lines` in time order, then moves the clock to `now`, firing every deadline on the
    /// way at its own time. Returns what changed. Lines of one time keep their given order. A
    /// line older than the clock counts at the clock, for every detector.
    ///
    /// The live owner calls it at each tick with the lines logged since the last one. A replay
    /// calls it once with a bundle's lines and the time of the last one.
    pub fn feed(&mut self, lines: &[Line], now: Timestamp) -> HostOutput {
        let mut refused_lines = Vec::new();
        let mut detector_lines = Vec::new();
        for line in lines {
            match signal::read(line) {
                Ok(Some(detector_line)) => detector_lines.push(detector_line),
                Ok(None) => {}
                Err(error) => refused_lines.push(RefusedLine {
                    at: line.at,
                    trace: line.trace_id().map(TraceKey::new),
                    error,
                }),
            }
        }
        // The owner may merge the lines of two logs, so the feed is not in time order. The sort
        // is stable: lines of one time keep the order they came in.
        detector_lines.sort_by_key(|line| line.at);
        // A `host.suspended` line is logged at the first tick after a wake, so lines stamped
        // earlier in the same feed would otherwise fire the deadlines inside the sleep.
        for line in &detector_lines {
            self.learn_suspended(line);
        }
        for line in &detector_lines {
            self.take(line);
        }
        self.advance_to(now);
        let mut output = std::mem::take(&mut self.output);
        output.refused_lines = refused_lines;
        output
    }

    fn learn_suspended(&mut self, line: &DetectorLine) {
        match &line.body {
            LineBody::Global(GlobalSignal::HostSuspended { asleep }) => {
                self.global.learn_suspended(SuspendedSpan {
                    start: line.at.saturating_sub(*asleep).unwrap_or(Timestamp::MIN),
                    end: line.at,
                });
            }
            LineBody::Global(GlobalSignal::Extension(_))
            | LineBody::Call { .. }
            | LineBody::Untraced => {}
        }
    }

    fn take(&mut self, line: &DetectorLine) {
        let at = self.clock.no_earlier_than(line.at);
        self.step_to(at);
        self.clock = Clock::At(at);
        let evidence = Evidence {
            line: line.name,
            at: line.at,
        };
        match &line.body {
            LineBody::Global(GlobalSignal::Extension(extension)) => {
                self.global.extension = *extension;
                self.settle_all(at, evidence);
            }
            LineBody::Global(GlobalSignal::HostSuspended { .. }) => self.settle_all(at, evidence),
            LineBody::Call { about, signal } => {
                self.take_call_line(about, signal, at, evidence);
            }
            LineBody::Untraced => {}
        }
    }

    fn take_call_line(
        &mut self,
        about: &CallRef,
        signal: &CallSignal,
        at: Timestamp,
        evidence: Evidence,
    ) {
        let key = &about.trace;
        // A call that opens again logs its stop just before `call.resumed`.
        let is_opening = matches!(
            signal,
            CallSignal::Moment(
                CallMoment::Started | CallMoment::Resumed | CallMoment::RecordingStopped
            )
        );
        if is_opening {
            self.forgotten.retain(|forgotten| forgotten != key);
        } else if self.forgotten.contains(key) {
            return;
        }
        // Only a moment that opens a call may create its slot. The native host logs caption lines
        // for a Meet call even when the capture driver, the one source of `call.started` and
        // `call.ended`, is absent; a slot made from those lines would never end.
        if !is_opening && !self.calls.contains_key(key) {
            return;
        }
        let slot = self
            .calls
            .entry(key.clone())
            .or_insert_with(|| CallSlot::new(at));
        slot.take(key, about, signal, at, &self.global, &mut self.output);
        slot.settle(key, at, evidence, &self.global, &mut self.output);
    }

    fn advance_to(&mut self, at: Timestamp) {
        let at = self.clock.no_earlier_than(at);
        self.step_to(at);
        self.clock = Clock::At(at);
        for slot in self.calls.values_mut() {
            slot.advance(at);
        }
        self.settle_all(at, Evidence { line: DEADLINE, at });
    }

    /// Fires every deadline up to `until`, each at its own time.
    fn step_to(&mut self, until: Timestamp) {
        while let Some(clock) = self.clock.time() {
            let next = self
                .calls
                .iter()
                .filter_map(|(key, slot)| {
                    slot.next_deadline(&self.global, clock)
                        .map(|deadline| (deadline, key))
                })
                .filter(|(deadline, _)| *deadline <= until)
                .min_by_key(|(deadline, _)| *deadline);
            let Some((deadline, key)) = next else {
                return;
            };
            let key = key.clone();
            self.clock = Clock::At(deadline);
            if let Some(slot) = self.calls.get_mut(&key) {
                slot.advance(deadline);
                let evidence = Evidence {
                    line: DEADLINE,
                    at: deadline,
                };
                slot.settle(&key, deadline, evidence, &self.global, &mut self.output);
            }
        }
    }

    fn settle_all(&mut self, at: Timestamp, evidence: Evidence) {
        for (key, slot) in &mut self.calls {
            slot.settle(key, at, evidence, &self.global, &mut self.output);
        }
    }

    #[must_use]
    pub fn snapshot(&self, call: &TraceKey) -> Option<CallSnapshot> {
        self.calls.get(call).map(CallSlot::snapshot)
    }

    /// Every call the host knows, oldest first.
    #[must_use]
    pub fn calls(&self) -> Vec<TraceKey> {
        let mut calls: Vec<(Timestamp, &TraceKey)> = self
            .calls
            .iter()
            .map(|(key, slot)| (slot.opened_at, key))
            .collect();
        calls.sort();
        calls.into_iter().map(|(_, key)| key.clone()).collect()
    }

    /// The calls open now, in key order, read without building their snapshots.
    #[must_use]
    pub fn open_calls(&self) -> Vec<TraceKey> {
        self.calls
            .iter()
            .filter(|(_, slot)| slot.is_open())
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The host's clock: the last line or step.
    #[must_use]
    pub fn clock(&self) -> Option<Timestamp> {
        self.clock.time()
    }

    /// Drops a call nothing reports on again.
    pub fn forget(&mut self, call: &TraceKey) {
        self.calls.remove(call);
        self.forgotten.push_back(call.clone());
        if self.forgotten.len() > KEPT_FORGOTTEN {
            self.forgotten.pop_front();
        }
    }
}
