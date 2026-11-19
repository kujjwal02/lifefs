//! The call lifecycle: one stored state per call, a pure [`step`], and the legal moves as a
//! table.
//!
//! Rewritten from meeting-capture `crates/app` (`calls.rs`, `call_status.rs`,
//! `browser_calls/call_book.rs`), which kept the call book and the status board in memory and
//! rebuilt them from logs at launch. Here the state is the stored value, so a restart reads it
//! back. The shell decides which call an event belongs to (session to call link, meeting code);
//! `step` only decides what the event does to that call.

mod intake;
mod line;
mod step;
mod table;

use jiff::{SignedDuration, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

pub use intake::LineIntake;
pub use line::{CallLine, LineClass};
pub use step::{CallRejection, CallTransitionError, latest_session_end, step};
pub use table::{CALL_TRANSITIONS, CallTransitionRule};

/// The two time limits `step` applies, passed in as input so the lifecycle stays pure. The server
/// reads the idle limit from its config; the rejoin window follows from it.
///
/// A call whose newest line, by its own time and by the time the server received it, is
/// [`idle_timeout`](Self::idle_timeout) old ends with [`CallEndReason::Idle`]: the browser quit
/// or crashed without a `call_ended`. A live Meet tab sends a heartbeat every minute, so a silent
/// meeting stays open. The server must also have been able to store the call's lines for this
/// long: quiet time starts when its [`LineIntake`] opened. A paused tab keeps its heartbeat, so a
/// pause of any length keeps the call open, and a browser that dies in a pause ends it idle.
///
/// A call that ended [`rejoin_window`](Self::rejoin_window) ago or less, with an end that was a
/// [`EndKind::Drop`], opens again on a rejoin or a late line and keeps its id. The window is twice the idle limit, so a rejoin stays
/// possible for one full idle limit after the end whatever the limit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallLimits {
    idle_timeout: SignedDuration,
}

impl CallLimits {
    /// The idle limit when the server config sets none: 5 min.
    pub const DEFAULT_IDLE_TIMEOUT_MS: u32 = 300_000;
    /// How often a live Meet tab sends a heartbeat. The extension's `HEARTBEAT_EVERY_MS`.
    pub const SESSION_HEARTBEAT_MS: u32 = 60_000;

    /// How close to another session's end, by capture time, a sibling's newest line must be for
    /// the sibling to hold the call: two heartbeats, so one late beat does not count as dead.
    #[must_use]
    pub fn sibling_live_window(self) -> SignedDuration {
        SignedDuration::from_millis(i64::from(Self::SESSION_HEARTBEAT_MS) * 2)
    }

    #[must_use]
    pub fn from_idle_timeout_ms(idle_timeout_ms: u32) -> Self {
        Self {
            idle_timeout: SignedDuration::from_millis(i64::from(idle_timeout_ms)),
        }
    }

    #[must_use]
    pub fn idle_timeout(self) -> SignedDuration {
        self.idle_timeout
    }

    #[must_use]
    pub fn rejoin_window(self) -> SignedDuration {
        self.idle_timeout * 2
    }
}

impl Default for CallLimits {
    fn default() -> Self {
        Self::from_idle_timeout_ms(Self::DEFAULT_IDLE_TIMEOUT_MS)
    }
}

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
            // Left and Kicked: the person pressed Leave, or the meeting removed them. TabClosed: the
            // person closed a tab that still showed the call; the worker sends it only for a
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
    /// The shell's periodic check of every open call. `last_received_at` is when the server
    /// last received a line for the call, on its own clock: a backlog upload carries old line
    /// times, and must not read as a quiet call. `intake` says whether the server could store
    /// lines, and since when: lines that waited out an outage are not quiet time either. A
    /// source pause is not an outage: the paused call's heartbeats keep arriving.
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
