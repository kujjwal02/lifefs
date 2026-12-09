//! The call moment lines the detectors read (`call.started`, `call.resumed`, `call.ended`,
//! `call.recording_stopped`, `call.recording_resumed`), from the orders the driver sends. Each
//! line carries the call's `call.id`, the keyed hash every capture line of the call carries, so
//! the detectors join the moments with the capture's own lines.

use lifefs_capture_supervisor::call_key_of_folder;
use lifefs_core::{CallKey, Platform, SourceKind};

use super::CaptureDriver;
use super::call_audio::{CallAudio, CaptureOrder, CaptureWish};

/// What happened to the call, as the detectors read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallMoment {
    /// The call opened, and no folder of its call key exists.
    Started,
    /// The call opened again: a folder of its call key exists, from this run or an earlier one.
    Resumed,
    Ended,
    /// The call's source holds it, as after the user's Stop, and nothing records.
    RecordingStopped,
    RecordingResumed,
}

impl CallMoment {
    const fn event_name(self) -> &'static str {
        match self {
            Self::Started => "call.started",
            Self::Resumed => "call.resumed",
            Self::Ended => "call.ended",
            Self::RecordingStopped => "call.recording_stopped",
            Self::RecordingResumed => "call.recording_resumed",
        }
    }
}

/// The moment an order marks, before the folder scan tells a start from a reopen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrderMoment {
    Opened,
    Known(CallMoment),
}

/// The moment `order`, sent from `current`, marks once the call has left `current` for `next`.
/// A call that stays in `current` is sent the order again at the next reconcile, which then
/// logs it. A retried start or resume after a refusal marks nothing: the first one did. Pure.
fn order_moment(current: CallAudio, order: CaptureOrder, next: CallAudio) -> Option<OrderMoment> {
    if next == current {
        return None;
    }
    match (current, order) {
        (CallAudio::Absent, CaptureOrder::Start) => Some(OrderMoment::Opened),
        // A call first seen held logged its opening and its stop then, and a call held while a
        // refused start waited logged its stop then.
        (CallAudio::Held, CaptureOrder::Resume)
        | (CallAudio::HeldUnstarted | CallAudio::HeldStartDue { .. }, CaptureOrder::Start) => {
            Some(OrderMoment::Known(CallMoment::RecordingResumed))
        }
        (
            CallAudio::Absent
            | CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureOrder::Pause,
        ) => Some(OrderMoment::Known(CallMoment::RecordingStopped)),
        (
            CallAudio::Absent
            | CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureOrder::Stop,
        ) => Some(OrderMoment::Known(CallMoment::Ended)),
        (
            CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureOrder::Start,
        )
        | (
            CallAudio::Absent
            | CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::StartDue { .. }
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureOrder::Resume,
        ) => None,
    }
}

/// What a call marks when `wish` moves it with no order sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnorderedMoment {
    /// The call opened held: its opening, then its stop.
    OpenedHeld,
    Known(CallMoment),
}

/// The moment a call marks when `wish` moves it from `current` to `next` with no order sent.
/// A call first seen held, or whose start the supervisor refused, has no order to send, yet
/// the detectors still need its opening, its holds and its end. Pure.
fn unordered_moment(
    current: CallAudio,
    wish: CaptureWish,
    next: CallAudio,
) -> Option<UnorderedMoment> {
    if next == current {
        return None;
    }
    match (current, wish) {
        (CallAudio::Absent, CaptureWish::Hold) => Some(UnorderedMoment::OpenedHeld),
        (CallAudio::StartDue { .. }, CaptureWish::Hold) => {
            Some(UnorderedMoment::Known(CallMoment::RecordingStopped))
        }
        (CallAudio::HeldStartDue { .. }, CaptureWish::Record) => {
            Some(UnorderedMoment::Known(CallMoment::RecordingResumed))
        }
        (
            CallAudio::StartDue { .. } | CallAudio::HeldStartDue { .. } | CallAudio::HeldUnstarted,
            CaptureWish::Ended,
        ) => Some(UnorderedMoment::Known(CallMoment::Ended)),
        (
            CallAudio::Absent
            | CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureWish::Record,
        )
        | (
            CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. },
            CaptureWish::Hold,
        )
        | (
            CallAudio::Absent
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::ResumeDue { .. },
            CaptureWish::Ended,
        ) => None,
    }
}

/// Whether a call that opens has been open before, as its call folders tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallOpening {
    New,
    /// A folder of the call key exists, from this run or an earlier one.
    Reopened,
    /// The order opens no call, so no folder was read.
    NotOpening,
}

impl CaptureDriver {
    /// Whether `order`, sent from `current`, reopens a call. Read before the order is sent,
    /// since a start makes the call's own folder.
    pub(super) fn opening_of(
        &self,
        call_key: &CallKey,
        current: CallAudio,
        order: CaptureOrder,
    ) -> CallOpening {
        match (current, order) {
            (CallAudio::Absent, CaptureOrder::Start) if self.has_folder_of(call_key) => {
                CallOpening::Reopened
            }
            (CallAudio::Absent, CaptureOrder::Start) => CallOpening::New,
            (
                CallAudio::Absent
                | CallAudio::HeldUnstarted
                | CallAudio::Recording
                | CallAudio::Held
                | CallAudio::StartDue { .. }
                | CallAudio::HeldStartDue { .. }
                | CallAudio::ResumeDue { .. },
                CaptureOrder::Start
                | CaptureOrder::Pause
                | CaptureOrder::Resume
                | CaptureOrder::Stop,
            ) => CallOpening::NotOpening,
        }
    }

    /// Logs the moment `order`, sent from `current`, marked for `call_key` once the call is in
    /// `next`, if any.
    pub(super) fn log_moment(
        &self,
        call_key: &CallKey,
        (current, order, next): (CallAudio, CaptureOrder, CallAudio),
        opening: CallOpening,
    ) {
        let moment = match order_moment(current, order, next) {
            None => return,
            Some(OrderMoment::Known(moment)) => moment,
            Some(OrderMoment::Opened) => match opening {
                CallOpening::Reopened => CallMoment::Resumed,
                CallOpening::New | CallOpening::NotOpening => CallMoment::Started,
            },
        };
        self.log_call_moment(call_key, moment);
    }

    /// Logs the moment `wish` marked for `call_key` when it moved the call from `current` to
    /// `next` with no order sent, if any.
    pub(super) fn log_unordered_moment(
        &self,
        call_key: &CallKey,
        (current, wish, next): (CallAudio, CaptureWish, CallAudio),
    ) {
        match unordered_moment(current, wish, next) {
            None => {}
            Some(UnorderedMoment::Known(moment)) => self.log_call_moment(call_key, moment),
            Some(UnorderedMoment::OpenedHeld) => {
                let opened = if self.has_folder_of(call_key) {
                    CallMoment::Resumed
                } else {
                    CallMoment::Started
                };
                self.log_call_moment(call_key, opened);
                self.log_call_moment(call_key, CallMoment::RecordingStopped);
            }
        }
    }

    fn log_call_moment(&self, call_key: &CallKey, moment: CallMoment) {
        let log_id = self.call_log_key.log_id(call_key.as_str());
        let source_kind = source_of(call_key).map(<&'static str>::from);
        tracing::info!(
            event.name = moment.event_name(),
            call.id = log_id.as_str(),
            source.kind = source_kind,
            "a call moment"
        );
    }

    /// Whether a call folder of `call_key` exists, from this run or an earlier one. An unread
    /// folder list reads as none. A Meet code names every meeting of a series, so a new meeting
    /// of a series reads as reopened: `call.resumed` opens a call the detectors hold as ended,
    /// where `call.started` would be refused, and on a call they do not hold it is a start.
    fn has_folder_of(&self, call_key: &CallKey) -> bool {
        let Ok(folders) = std::fs::read_dir(&self.call_media) else {
            return false;
        };
        folders.flatten().any(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(call_key_of_folder)
                .as_ref()
                == Some(call_key)
        })
    }
}

/// The source a call key names. Only Meet codes and huddle ids are call keys.
fn source_of(call_key: &CallKey) -> Option<SourceKind> {
    match call_key.platform() {
        Platform::Meet => Some(SourceKind::Meet),
        Platform::Slack => Some(SourceKind::SlackHuddle),
        Platform::Teams | Platform::Zoom | Platform::Other => None,
    }
}
