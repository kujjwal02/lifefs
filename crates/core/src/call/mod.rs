//! The call lifecycle: one stored state per call, a pure [`step`], and the legal moves as a
//! table.
//!
//! Rewritten from meeting-capture `crates/app` (`calls.rs`, `call_status.rs`,
//! `browser_calls/call_book.rs`), which kept the call book and the status board in memory and
//! rebuilt them from logs at launch. Here the state is the stored value, so a restart reads it
//! back. The shell decides which call an event belongs to (session to call link, meeting code);
//! `step` only decides what the event does to that call.

mod intake;
mod limits;
mod line;
mod session;
mod step;
mod table;

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

pub use intake::LineIntake;
pub use limits::{CallLimits, IdleFloor, IdleTimeoutBelowFloor};
pub use line::{CallLine, LineClass, LineContent, WithheldLine};
pub use session::{CallSession, SessionSpan, idle_settle_end, meeting_boundary};
pub use step::{CallRejection, CallTransitionError, latest_session_end, step};
pub use table::{CALL_TRANSITIONS, CallTransitionRule};

/// Where a call is. Every change goes through [`step`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Call {
    /// A source reported the call open. No caption or roster line has arrived yet.
    Detected { last_heard_at: Timestamp },
    /// A caption or roster line arrived.
    Recording { last_heard_at: Timestamp },
    /// The user stopped it from the extension popup or the huddle reader. Its heartbeats keep it
    /// open; no content arrives until the resume.
    Paused { last_heard_at: Timestamp },
    /// It ended. After a drop, a rejoin within [`CallLimits::rejoin_window`] of `ended_at` opens
    /// it again; after a deliberate end, never. A drop is provisional: a later end with a more
    /// precise reason ([`EndPrecision`]) within the rejoin window settles `reason` and `ended_at`.
    Ended {
        reason: CallEndReason,
        ended_at: Timestamp,
    },
}

impl Call {
    /// The newest line time the call heard, while it is open.
    #[must_use]
    pub fn last_heard_at(&self) -> Option<Timestamp> {
        match self {
            Call::Detected { last_heard_at }
            | Call::Recording { last_heard_at }
            | Call::Paused { last_heard_at } => Some(*last_heard_at),
            Call::Ended { .. } => None,
        }
    }

    /// Whether no session can open the call again at `now`: it ended deliberately, or it ended
    /// in a drop more than [`CallLimits::rejoin_window`] ago. A late line said before the end
    /// still joins its record.
    #[must_use]
    pub fn has_ended_for_good(&self, now: Timestamp, limits: CallLimits) -> bool {
        match self {
            Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => false,
            Call::Ended { reason, ended_at } => match reason.end_kind() {
                EndKind::Deliberate => true,
                EndKind::Drop => now.duration_since(*ended_at) > limits.rejoin_window(),
            },
        }
    }

    /// A call a source reported open at `at`.
    #[must_use]
    pub fn detected(at: Timestamp) -> Self {
        Call::Detected { last_heard_at: at }
    }

    /// The state without its data: the stored `state` column.
    #[must_use]
    pub fn kind(&self) -> CallState {
        match self {
            Call::Detected { .. } => CallState::Detected,
            Call::Recording { .. } => CallState::Recording,
            Call::Paused { .. } => CallState::Paused,
            Call::Ended { .. } => CallState::Ended,
        }
    }
}

/// The name of a [`Call`] state, for the `state` column, the transition table and filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallState {
    Detected,
    Recording,
    Paused,
    Ended,
}

impl ClosedSet for CallState {
    const FIELD: &'static str = "call_state";
}

/// Why a call ended. The first five come from the source; the rest the app or the user decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallEndReason {
    Left,
    TabClosed,
    Kicked,
    PageUnload,
    /// The huddle window closed, or the watcher stopped reading it.
    WindowClosed,
    /// No line of any kind reached the call for [`CallLimits::idle_timeout`].
    Idle,
    /// The user pressed Stop on the tray's live call row.
    UserStopped,
}

impl ClosedSet for CallEndReason {
    const FIELD: &'static str = "call_end_reason";
}

/// Whether an end was the person's choice or the meeting's own, or a loss. Only a drop may
/// rejoin; see [`CallEndReason::end_kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndKind {
    /// The call stopped being heard without anyone ending it.
    Drop,
    /// The person left, the meeting ended, the window closed or the person stopped recording.
    Deliberate,
}

impl CallEndReason {
    /// Decision 55: a deliberate end is final and only a drop rejoins. Each reason is placed
    /// here once, and the call book reads this and nothing else.
    #[must_use]
    pub fn end_kind(self) -> EndKind {
        match self {
            // Left and Kicked: the person pressed Leave, or the meeting removed them. TabClosed:
            // the person closed a tab that still showed the call; the worker sends it only for a
            // session that was attached, and ends an already-away one as PageUnload. WindowClosed:
            // the huddle window closed or the reader was told to stop, an act and not a loss.
            // UserStopped: the person stopped recording.
            CallEndReason::Left
            | CallEndReason::Kicked
            | CallEndReason::TabClosed
            | CallEndReason::WindowClosed
            | CallEndReason::UserStopped => EndKind::Deliberate,
            // PageUnload: the page went away without a Leave (a crash, a reload, the call controls
            // vanishing). Idle: no line arrived, as when the browser or the desktop died.
            CallEndReason::PageUnload | CallEndReason::Idle => EndKind::Drop,
        }
    }
}

/// How much an end reason knows, lowest first. An end settles only to a reason that knows more
/// (decision 55): the server guesses `Idle` from silence, a `PageUnload` saw the page go, and a
/// deliberate reason saw the person act. Each reason is placed once, in
/// [`CallEndReason::precision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EndPrecision {
    /// The server heard nothing for the idle limit.
    Guessed,
    /// A source saw its page or window go, with no act by the person.
    Seen,
    /// The person or the meeting ended it. Final.
    Deliberate,
}

impl CallEndReason {
    /// How much this reason knows. Agrees with [`end_kind`](Self::end_kind): every deliberate
    /// reason is [`EndPrecision::Deliberate`], and only those.
    #[must_use]
    pub fn precision(self) -> EndPrecision {
        match self {
            CallEndReason::Idle => EndPrecision::Guessed,
            CallEndReason::PageUnload => EndPrecision::Seen,
            CallEndReason::Left
            | CallEndReason::Kicked
            | CallEndReason::TabClosed
            | CallEndReason::WindowClosed
            | CallEndReason::UserStopped => EndPrecision::Deliberate,
        }
    }
}

/// An end the source itself reports. A subset of [`CallEndReason`], so a source cannot claim
/// an end only the app may decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SourceEndReason {
    Left,
    TabClosed,
    Kicked,
    PageUnload,
    WindowClosed,
}

impl ClosedSet for SourceEndReason {
    const FIELD: &'static str = "source_end_reason";
}

impl From<SourceEndReason> for CallEndReason {
    fn from(reason: SourceEndReason) -> Self {
        match reason {
            SourceEndReason::Left => CallEndReason::Left,
            SourceEndReason::TabClosed => CallEndReason::TabClosed,
            SourceEndReason::Kicked => CallEndReason::Kicked,
            SourceEndReason::PageUnload => CallEndReason::PageUnload,
            SourceEndReason::WindowClosed => CallEndReason::WindowClosed,
        }
    }
}

/// What a source heard on an open call. Captions and roster lines show the call is live and
/// move it to `Recording`; the others only keep it from going idle. A heartbeat carries nothing
/// but the session being alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallSignal {
    Caption,
    Roster,
    Chat,
    Health,
    Heartbeat,
}

impl ClosedSet for CallSignal {
    const FIELD: &'static str = "call_signal";
}

/// Everything that can happen to a call. Time comes in with the event, so `step` stays pure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum CallEvent {
    Heard {
        signal: CallSignal,
        at: Timestamp,
    },
    PauseRequested {
        at: Timestamp,
    },
    ResumeRequested {
        at: Timestamp,
    },
    SourceEnded {
        reason: SourceEndReason,
        at: Timestamp,
    },
    /// The shell's periodic check of every open call. A call quiet for the idle limit ends
    /// `Idle` at its last line. `last_received_at` is when the server
    /// last received a line for the call, on its own clock: a backlog upload carries old line
    /// times, and must not read as a quiet call. `intake` says whether the server could store
    /// lines, and since when: lines that waited out an outage are not quiet time either.
    IdleChecked {
        at: Timestamp,
        last_received_at: Timestamp,
        intake: LineIntake,
    },
    UserStopped {
        at: Timestamp,
    },
    /// A new session of the same meeting, or a late line of a session whose call ended.
    Rejoined {
        at: Timestamp,
    },
    /// A new session of the call's meeting started at `at`, and the open call heard nothing for
    /// the idle limit before it: the call's sessions died unseen (the Mac shut down mid call).
    /// The call ends `Idle` at its last line, so the new session cannot join a stale call.
    SessionStartedAfterSilence {
        at: Timestamp,
    },
    /// The sessions of the next meeting with the same key moved to a call of their own
    /// (decision 55): they joined this call only because its deliberate end arrived late.
    /// `last_line_at` is the newest line left in this call, so an open call is heard then, and an
    /// idle end lands there.
    NextMeetingSplit {
        last_line_at: Timestamp,
    },
}

impl CallEvent {
    #[must_use]
    pub fn kind(&self) -> CallEventKind {
        match self {
            CallEvent::Heard { .. } => CallEventKind::Heard,
            CallEvent::PauseRequested { .. } => CallEventKind::PauseRequested,
            CallEvent::ResumeRequested { .. } => CallEventKind::ResumeRequested,
            CallEvent::SourceEnded { .. } => CallEventKind::SourceEnded,
            CallEvent::IdleChecked { .. } => CallEventKind::IdleChecked,
            CallEvent::UserStopped { .. } => CallEventKind::UserStopped,
            CallEvent::Rejoined { .. } => CallEventKind::Rejoined,
            CallEvent::SessionStartedAfterSilence { .. } => {
                CallEventKind::SessionStartedAfterSilence
            }
            CallEvent::NextMeetingSplit { .. } => CallEventKind::NextMeetingSplit,
        }
    }
}

/// The name of a [`CallEvent`], for the transition table and the `cause` column of a call
/// transitions table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallEventKind {
    Heard,
    PauseRequested,
    ResumeRequested,
    SourceEnded,
    IdleChecked,
    UserStopped,
    Rejoined,
    SessionStartedAfterSilence,
    NextMeetingSplit,
}

impl CallEvent {
    /// The event a session's own end sends to its call. `None` for `Idle`, which only the
    /// server's sweep decides, never a session.
    #[must_use]
    pub fn session_end(reason: CallEndReason, at: Timestamp) -> Option<Self> {
        let source = match reason {
            CallEndReason::Left => SourceEndReason::Left,
            CallEndReason::TabClosed => SourceEndReason::TabClosed,
            CallEndReason::Kicked => SourceEndReason::Kicked,
            CallEndReason::PageUnload => SourceEndReason::PageUnload,
            CallEndReason::WindowClosed => SourceEndReason::WindowClosed,
            CallEndReason::UserStopped => return Some(CallEvent::UserStopped { at }),
            CallEndReason::Idle => return None,
        };
        Some(CallEvent::SourceEnded { reason: source, at })
    }
}

impl ClosedSet for CallEventKind {
    const FIELD: &'static str = "call_event";
}
