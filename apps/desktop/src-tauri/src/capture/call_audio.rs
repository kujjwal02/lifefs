//! The audio of one call as the app drives it. The call sources say what they wish; `step`
//! turns a wish into at most one order for the capture supervisor.

use jiff::{SignedDuration, Timestamp};

/// What a call's source wants for the call's audio now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureWish {
    /// The call is live and nothing pauses it.
    Record,
    /// The call is live, and the user stopped it. No sample may be written.
    Hold,
    /// The call ended, or the source no longer reports it.
    Ended,
}

/// Where the app has driven one call's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallAudio {
    /// The supervisor holds nothing for the call.
    Absent,
    /// The call's source held it from the first sight, so nothing was ever started for it. The
    /// supervisor holds nothing. Kept apart from `Absent` so the call's opening is told once.
    HeldUnstarted,
    Recording,
    /// Paused: the helper is stopped and the next `Record` wish starts a new segment.
    Held,
    /// The supervisor holds nothing for the call: it refused a start, or a pause it refused was
    /// turned into a stop. A `Record` wish at or after `retry_at` starts a new folder.
    StartDue {
        retry_at: Timestamp,
        refusals: u8,
    },
    /// A `StartDue` call its source then held. The supervisor holds nothing. Kept apart from
    /// `StartDue` so the hold and the next `Record` wish are each told once, and the retry wait
    /// survives the hold.
    HeldStartDue {
        retry_at: Timestamp,
        refusals: u8,
    },
    /// The supervisor refused a resume and still holds the paused capture. A `Record` wish at or
    /// after `retry_at` resumes it.
    ResumeDue {
        retry_at: Timestamp,
        refusals: u8,
    },
}

/// What the app asks of the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CaptureOrder {
    Start,
    Pause,
    Resume,
    Stop,
}

/// The waits after the first, second and later refusals. A refusal is the supervisor's own
/// answer (a folder it cannot make, a busy call thread), which clears in seconds or not soon.
const RETRY_AFTER_S: [i64; 3] = [5, 30, 120];

impl CallAudio {
    /// The next state and the order that reaches it. A call that starts held gets no capture
    /// until it is first allowed to record, and waits in `HeldUnstarted` until then. A call held
    /// while a refused start waits keeps its retry time in `HeldStartDue`. A held wish
    /// always sends a pause to a call the supervisor may hold, so a resume it took late never
    /// records a held call.
    #[must_use]
    pub(super) fn step(self, wish: CaptureWish, now: Timestamp) -> (Self, Option<CaptureOrder>) {
        match (self, wish) {
            (Self::Absent | Self::HeldUnstarted, CaptureWish::Record) => {
                (Self::Recording, Some(CaptureOrder::Start))
            }
            (Self::Absent, CaptureWish::Hold) => (Self::HeldUnstarted, None),
            (
                Self::StartDue { retry_at, .. } | Self::HeldStartDue { retry_at, .. },
                CaptureWish::Record,
            ) if now >= retry_at => (Self::Recording, Some(CaptureOrder::Start)),
            (Self::StartDue { retry_at, refusals }, CaptureWish::Hold) => {
                (Self::HeldStartDue { retry_at, refusals }, None)
            }
            (Self::HeldStartDue { retry_at, refusals }, CaptureWish::Record) => {
                (Self::StartDue { retry_at, refusals }, None)
            }
            (Self::Recording | Self::ResumeDue { .. }, CaptureWish::Hold) => {
                (Self::Held, Some(CaptureOrder::Pause))
            }
            (Self::Held, CaptureWish::Record) => (Self::Recording, Some(CaptureOrder::Resume)),
            (Self::ResumeDue { retry_at, .. }, CaptureWish::Record) if now >= retry_at => {
                (Self::Recording, Some(CaptureOrder::Resume))
            }
            (Self::Recording | Self::Held | Self::ResumeDue { .. }, CaptureWish::Ended) => {
                (Self::Absent, Some(CaptureOrder::Stop))
            }
            (
                Self::StartDue { .. } | Self::HeldStartDue { .. } | Self::HeldUnstarted,
                CaptureWish::Ended,
            ) => (Self::Absent, None),
            (Self::Absent, CaptureWish::Ended)
            | (
                Self::Recording | Self::ResumeDue { .. } | Self::StartDue { .. },
                CaptureWish::Record,
            )
            | (Self::Held | Self::HeldUnstarted | Self::HeldStartDue { .. }, CaptureWish::Hold) => {
                (self, None)
            }
        }
    }

    /// The state after the supervisor refused a start, from `self`, the state the start was
    /// sent from. Each refusal in a row waits longer.
    #[must_use]
    pub(super) fn start_refused(self, now: Timestamp) -> Self {
        let refusals = match self {
            Self::StartDue { refusals, .. } | Self::HeldStartDue { refusals, .. } => {
                refusals.saturating_add(1)
            }
            Self::Absent
            | Self::HeldUnstarted
            | Self::Recording
            | Self::Held
            | Self::ResumeDue { .. } => 1,
        };
        Self::StartDue {
            retry_at: retry_at(now, refusals),
            refusals,
        }
    }

    /// The state after the supervisor refused a resume, from `self`, the state the resume was
    /// sent from.
    #[must_use]
    pub(super) fn resume_refused(self, now: Timestamp) -> Self {
        let refusals = match self {
            Self::ResumeDue { refusals, .. } => refusals.saturating_add(1),
            Self::Absent
            | Self::HeldUnstarted
            | Self::Recording
            | Self::Held
            | Self::StartDue { .. }
            | Self::HeldStartDue { .. } => 1,
        };
        Self::ResumeDue {
            retry_at: retry_at(now, refusals),
            refusals,
        }
    }

    /// Whether the supervisor holds a capture and a folder for the call in this state.
    #[must_use]
    pub(super) const fn holds_capture(self) -> bool {
        match self {
            Self::Recording | Self::Held | Self::ResumeDue { .. } => true,
            Self::Absent
            | Self::HeldUnstarted
            | Self::StartDue { .. }
            | Self::HeldStartDue { .. } => false,
        }
    }

    /// Whether the call's audio records now. A held capture records nothing, so it does not
    /// keep the call live on its own.
    #[must_use]
    pub(super) const fn is_recording(self) -> bool {
        match self {
            Self::Recording => true,
            Self::Absent
            | Self::HeldUnstarted
            | Self::Held
            | Self::StartDue { .. }
            | Self::HeldStartDue { .. }
            | Self::ResumeDue { .. } => false,
        }
    }

    #[must_use]
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::HeldUnstarted => "held_unstarted",
            Self::Recording => "recording",
            Self::Held => "held",
            Self::StartDue { .. } => "start_due",
            Self::HeldStartDue { .. } => "held_start_due",
            Self::ResumeDue { .. } => "resume_due",
        }
    }
}

fn retry_at(now: Timestamp, refusals: u8) -> Timestamp {
    let index = usize::from(refusals.saturating_sub(1));
    let wait_s = RETRY_AFTER_S
        .get(index)
        .or(RETRY_AFTER_S.last())
        .copied()
        .unwrap_or_default();
    now.checked_add(SignedDuration::from_secs(wait_s))
        .unwrap_or(Timestamp::MAX)
}
