//! One call: its detectors, each detector's problem watch, its notices and its history.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};

mod snapshot;

use super::history::History;
use super::notices::{Notice, NoticeBook};
use super::output::{CallNotice, CaptionState, Edge, Evidence, HostOutput};
use super::phase::{CallPhase, PhaseEffect};
use super::rules::CallDetectors;
use super::watch::{self, Change, NoticeSent, ProblemWatch, WatchEvent, WatchRefusal};
use crate::captions::CaptionTally;
use crate::context::{CallContext, CallFacts, FactEvent, GlobalContext, UserRecording};
use crate::detector::DetectorKind;
use crate::ids::{CallLogId, TraceKey};
use crate::problem::Problem;
use crate::signal::{CallMoment, CallRef, CallSignal};

/// A problem that lasts this long gets a notification. Shorter ones are reconnects and pauses.
const NOTICE_AFTER: SignedDuration = SignedDuration::from_secs(30);

/// What `apply` did to a watch.
enum Applied {
    Moved(Option<Change>),
    /// The watch had no rule for the event. It stays as it was.
    Refused,
}

impl Applied {
    fn change(self) -> Option<Change> {
        match self {
            Self::Moved(change) => change,
            Self::Refused => None,
        }
    }
}

pub(crate) struct CallSlot {
    call_id: Option<CallLogId>,
    pub(crate) opened_at: Timestamp,
    phase: CallPhase,
    facts: CallFacts,
    /// The captions the call got. They count before any line names the platform.
    captions: CaptionTally,
    rules: CallDetectors,
    watches: BTreeMap<DetectorKind, ProblemWatch>,
    notices: NoticeBook,
    history: History,
}

impl CallSlot {
    pub(crate) fn new(opened_at: Timestamp) -> Self {
        Self {
            call_id: None,
            opened_at,
            phase: CallPhase::Open,
            facts: CallFacts::default(),
            captions: CaptionTally::new(opened_at),
            rules: CallDetectors::new(opened_at),
            watches: BTreeMap::new(),
            notices: NoticeBook::default(),
            history: History::default(),
        }
    }

    fn is_open(&self) -> bool {
        self.phase == CallPhase::Open
    }

    /// The earliest moment after `clock` at which a detector or a notice could change.
    pub(crate) fn next_deadline(
        &self,
        global: &GlobalContext,
        clock: Timestamp,
    ) -> Option<Timestamp> {
        if !self.is_open() {
            return None;
        }
        let context = self.context(global);
        let detector_deadlines = self
            .rules
            .each()
            .filter_map(|detector| detector.next_deadline(&context));
        let notice_deadlines = self
            .watches
            .values()
            .filter_map(|watch| notice_due(*watch, global))
            .map(|since| context.deadline(since, NOTICE_AFTER));
        detector_deadlines
            .chain(notice_deadlines)
            .filter(|deadline| *deadline > clock)
            .min()
    }

    fn context<'a>(&'a self, global: &'a GlobalContext) -> CallContext<'a> {
        CallContext {
            facts: &self.facts,
            global,
            captions: &self.captions,
        }
    }

    /// Gives one signal, from a line counted at `at`, to the call's phase, captions and
    /// detectors.
    pub(crate) fn take(
        &mut self,
        key: &TraceKey,
        about: &CallRef,
        signal: &CallSignal,
        at: Timestamp,
        global: &GlobalContext,
        output: &mut HostOutput,
    ) {
        if self.call_id.is_none() {
            self.call_id.clone_from(&about.call_id);
        }
        if let Some(platform) = about.platform {
            self.rules.learn_platform(platform, self.opened_at);
        }
        if let CallSignal::Moment(moment) = signal {
            self.move_phase(key, *moment, at, output);
        }
        self.take_captions(signal, at);
        let context = CallContext {
            facts: &self.facts,
            global,
            captions: &self.captions,
        };
        for detector in self.rules.each_mut() {
            detector.take(signal, at, &context);
        }
        if let Some(event) = FactEvent::of(signal) {
            self.facts = self.facts.step(event);
        }
    }

    fn take_captions(&mut self, signal: &CallSignal, at: Timestamp) {
        match signal {
            CallSignal::Captions(report) => self.captions.take(report),
            CallSignal::Moment(CallMoment::Resumed) => self.captions.wait_again(at),
            // A resume after the user's stop waits for a fresh caption, as a rejoin does.
            CallSignal::Moment(CallMoment::RecordingResumed) => {
                if self.facts.recording == UserRecording::StoppedByUser {
                    self.captions.wait_again(at);
                }
            }
            CallSignal::Moment(
                CallMoment::Started | CallMoment::Ended | CallMoment::RecordingStopped,
            )
            | CallSignal::Meet(_)
            | CallSignal::Huddle(_)
            | CallSignal::Audio(_)
            | CallSignal::Video(_)
            | CallSignal::ClockOnly => {}
        }
    }

    pub(crate) fn advance(&mut self, at: Timestamp) {
        for detector in self.rules.each_mut() {
            detector.advance(at);
        }
    }

    fn move_phase(
        &mut self,
        key: &TraceKey,
        moment: CallMoment,
        at: Timestamp,
        output: &mut HostOutput,
    ) {
        match self.phase.step(moment, at) {
            Ok((phase, effects)) => {
                self.phase = phase;
                for effect in effects {
                    self.run_effect(key, effect, at, output);
                }
            }
            Err(refusal) => self.log_phase_refusal(refusal.from, refusal.moment),
        }
    }

    fn run_effect(
        &mut self,
        key: &TraceKey,
        effect: PhaseEffect,
        at: Timestamp,
        output: &mut HostOutput,
    ) {
        match effect {
            PhaseEffect::CloseWatches => {
                let kinds: Vec<DetectorKind> = self.watches.keys().copied().collect();
                for kind in kinds {
                    self.apply(kind, WatchEvent::CallEnded, at);
                }
                self.history.close_all(at);
            }
            PhaseEffect::AnnounceEnd => {
                if let Some(notice) = self.notices.call_ended(self.captions.count) {
                    output.notices.push(self.notice(key, at, notice));
                }
            }
            PhaseEffect::ForgetOutages => self.notices.call_resumed(),
        }
    }

    fn log_phase_refusal(&self, from: &'static str, moment: &'static str) {
        tracing::error!(
            call.id = self.call_id.as_ref().map(CallLogId::as_str),
            lifecycle.name = "call_phase",
            lifecycle.from = from,
            lifecycle.event = moment,
            "a call phase refused a moment"
        );
    }

    pub(crate) fn notice(&self, key: &TraceKey, at: Timestamp, notice: Notice) -> CallNotice {
        CallNotice {
            call: key.clone(),
            call_id: self.call_id.clone(),
            platform: self.rules.captions.platform(),
            at,
            notice,
        }
    }

    /// Steps `kind`'s watch and records the change in the history.
    fn apply(&mut self, kind: DetectorKind, event: WatchEvent, at: Timestamp) -> Applied {
        let watch = self
            .watches
            .get(&kind)
            .copied()
            .unwrap_or(ProblemWatch::Clear);
        match watch::step(watch, event, at) {
            Ok((next, change)) => {
                self.watches.insert(kind, next);
                if let Some(change) = change {
                    self.history.record(kind, change, at);
                }
                Applied::Moved(change)
            }
            Err(refusal) => {
                self.log_watch_refusal(&refusal);
                Applied::Refused
            }
        }
    }

    fn log_watch_refusal(&self, refusal: &WatchRefusal) {
        tracing::error!(
            call.id = self.call_id.as_ref().map(CallLogId::as_str),
            lifecycle.name = "problem_watch",
            lifecycle.from = refusal.from,
            lifecycle.event = refusal.event,
            "a problem watch refused an event"
        );
    }

    /// Compares each detector's problem with its watch and records what changed at `at`.
    pub(crate) fn settle(
        &mut self,
        key: &TraceKey,
        at: Timestamp,
        evidence: Evidence,
        global: &GlobalContext,
        output: &mut HostOutput,
    ) {
        if !self.is_open() {
            return;
        }
        let context = self.context(global);
        let seen: Vec<(DetectorKind, Option<Problem>, Option<Timestamp>)> = self
            .rules
            .each()
            .map(|detector| {
                (
                    detector.kind(),
                    detector.problem(&context),
                    detector.began_at(),
                )
            })
            .collect();
        let mut notices = Vec::new();
        for (kind, current, began_at) in seen {
            let is_raise = current.is_some() && !self.is_watch_open(kind);
            // A detector that knows when its problem began, as the supervisor reports an audio
            // outage, stamps the raise there. The edge still comes out at `at`.
            let stamp = match began_at {
                Some(began_at) if is_raise => began_at.min(at),
                Some(_) | None => at,
            };
            let change = self.apply(kind, WatchEvent::Seen(current), stamp).change();
            if current.is_none() {
                notices.extend(self.notices.capture_clear(kind, self.facts));
            }
            if let Some(change) = change {
                output.edges.push(Edge {
                    call: key.clone(),
                    call_id: self.call_id.clone(),
                    platform: self.rules.captions.platform(),
                    at,
                    detector: kind,
                    change,
                    evidence,
                });
            }
        }
        self.notice_lasting(at, global, &mut notices);
        if self.caption_state() == CaptionState::Recording {
            notices.extend(
                self.notices
                    .captions_recording(self.captions.flow.last_at()),
            );
        }
        output.notices.extend(
            notices
                .into_iter()
                .map(|notice| self.notice(key, at, notice)),
        );
    }

    fn is_watch_open(&self, kind: DetectorKind) -> bool {
        match self.watches.get(&kind) {
            Some(ProblemWatch::Open(_)) => true,
            Some(ProblemWatch::Clear) | None => false,
        }
    }

    fn notice_lasting(&mut self, at: Timestamp, global: &GlobalContext, notices: &mut Vec<Notice>) {
        let context = self.context(global);
        let lasted: Vec<(DetectorKind, Problem)> = self
            .watches
            .iter()
            .filter_map(|(kind, watch)| {
                let since = notice_due(*watch, global)?;
                let ProblemWatch::Open(outage) = watch else {
                    return None;
                };
                (context.elapsed(since, at) >= NOTICE_AFTER).then_some((*kind, outage.problem))
            })
            .collect();
        for (kind, problem) in lasted {
            // A refused `Lasted` leaves the span unmarked and the user untold.
            if matches!(self.apply(kind, WatchEvent::Lasted, at), Applied::Moved(_)) {
                self.history.mark_noticed(kind, at);
                notices.extend(self.notices.problem_lasted(kind, problem, at));
            }
        }
    }
}

/// Since when an open problem waits for its notification. `None`: it gets none, or got it.
fn notice_due(watch: ProblemWatch, global: &GlobalContext) -> Option<Timestamp> {
    match watch {
        ProblemWatch::Open(outage)
            if outage.notice == NoticeSent::Pending
                && outage.problem.deserves_notice(global.extension) =>
        {
            Some(outage.since)
        }
        ProblemWatch::Open(_) | ProblemWatch::Clear => None,
    }
}
