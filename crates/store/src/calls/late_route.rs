//! Where a line goes when its session's call has ended. `book.rs` routes by it, and
//! `withheld.rs` reads it before the insert to choose the line's body, so the two cannot
//! disagree on which lines reach a stopped call's record only.

use jiff::Timestamp;
use lifefs_core::{CallEndReason, CallSession, EndKind, LineClass};

use super::sessions::UseInNote;

/// The path of a line of a session linked to an ended call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LateRoute {
    /// A session end joins the call, in its input when said before the end, and may settle a
    /// drop end.
    End(UseInNote),
    /// Said before the end, uploaded after: it joins the call's input.
    SaidBefore,
    /// A signal said after the end joins the call's record only.
    Record,
    /// Speech, a start or a heartbeat said after a deliberate end: the session decides, by
    /// [`after_deliberate_end`].
    AfterDeliberateEnd,
    /// Said after a drop, or a resume after any end: it rejoins the call when core's `step`
    /// allows it, or a heartbeat joins the record, or the line opens a new call.
    AfterEnd,
}

/// Where a session's line goes after a deliberate end, once its session is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AfterDeliberate {
    /// The session ended (its own end, or the Stop): the line joins the call's record only.
    Record,
    /// The session never ended, so it is still in the meeting: the line opens a new call.
    OpenNew,
}

/// The route of a line of class `class` said at `at`, on a call that ended at `ended_at`.
pub(super) fn late_route(
    reason: CallEndReason,
    ended_at: Timestamp,
    class: LineClass,
    at: Timestamp,
) -> LateRoute {
    // Said before the tab left or the user stopped, uploaded after: the call's note needs it.
    // An idle end has no such edge, since a backlog upload carries old times by nature.
    let use_in_note = if at <= ended_at && reason != CallEndReason::Idle {
        UseInNote::Yes
    } else {
        UseInNote::No
    };
    let is_deliberate = reason.end_kind() == EndKind::Deliberate;
    match (class, use_in_note) {
        (LineClass::End, UseInNote::Yes | UseInNote::No) => LateRoute::End(use_in_note),
        (
            LineClass::Signal
            | LineClass::Speech
            | LineClass::SessionStart
            | LineClass::Resume
            | LineClass::Alive,
            UseInNote::Yes,
        ) => LateRoute::SaidBefore,
        (LineClass::Signal, UseInNote::No) => LateRoute::Record,
        (LineClass::Speech | LineClass::SessionStart | LineClass::Alive, UseInNote::No)
            if is_deliberate =>
        {
            LateRoute::AfterDeliberateEnd
        }
        (
            LineClass::Speech | LineClass::SessionStart | LineClass::Resume | LineClass::Alive,
            UseInNote::No,
        ) => LateRoute::AfterEnd,
    }
}

/// The path of a line after a deliberate end, from the session as the line leaves it.
pub(super) fn after_deliberate_end(session: CallSession) -> AfterDeliberate {
    match session {
        CallSession::Attached => AfterDeliberate::OpenNew,
        CallSession::Ended { .. } => AfterDeliberate::Record,
    }
}
