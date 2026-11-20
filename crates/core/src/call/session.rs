//! One session of a call (a Meet tab, a huddle window) and whether it still holds its call, as
//! its own lines say. The call's end is decided from its sessions' ends.
//!
//! The session has no transitions table: each move is caused by one stored line of the session,
//! kept in `call_lines`, or by a call rejoin, kept in `call_transitions`. Replaying those
//! rebuilds it.

use jiff::Timestamp;

use super::{CallEndReason, CallLine, EndKind};

/// Whether a session still holds its call. One state holds the end, so no session is attached
/// with an end left over from before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallSession {
    /// The session's source is in the meeting, as far as its lines say.
    Attached,
    /// The session ended at `at`: by its own end line, or because it was silent through a drop
    /// end its call rejoined after, or because the tray stopped its call.
    Ended {
        reason: CallEndReason,
        at: Timestamp,
    },
}

impl CallSession {
    /// The session after one of its lines, said at `at`.
    ///
    /// - An end line ends it, unless it holds an end that knows more: a tab's `page_unload`
    ///   after its `left` keeps the `left`.
    /// - Any other known line said after a drop end shows the session came back, so it is
    ///   attached again. A drop end is a guess or a page that went away, never the person's act.
    /// - A line said after a deliberate end leaves the end: the tab had not heard of the end
    ///   yet. Only a new call relinks such a session.
    #[must_use]
    pub fn after_line(self, line: &CallLine, at: Timestamp) -> Self {
        match line {
            CallLine::SourceEnded(reason) => self.ended(CallEndReason::from(*reason), at),
            CallLine::UserStopped => self.ended(CallEndReason::UserStopped, at),
            CallLine::Opened { .. }
            | CallLine::Heard(_)
            | CallLine::Titled { .. }
            | CallLine::PauseRequested
            | CallLine::ResumeRequested => self.heard(at),
            CallLine::Unrecognised => self,
        }
    }

    /// Whether this session, whose newest line was said at `last_line_at`, kept its meeting going
    /// past `at`, another session's deliberate end: attached and heard after it, or ended by a
    /// drop after it. Such a session was there, so the end did not end the meeting.
    #[must_use]
    pub fn kept_meeting_past(self, last_line_at: Timestamp, at: Timestamp) -> bool {
        match self {
            CallSession::Attached => last_line_at > at,
            CallSession::Ended {
                reason,
                at: ended_at,
            } => match reason.end_kind() {
                EndKind::Drop => ended_at > at,
                EndKind::Deliberate => false,
            },
        }
    }

    fn ended(self, reason: CallEndReason, at: Timestamp) -> Self {
        match self {
            // An end that knows more stands; between two that know as much, the later one.
            CallSession::Ended {
                reason: held,
                at: held_at,
            } if held.precision() > reason.precision()
                || (held.precision() == reason.precision() && held_at > at) =>
            {
                self
            }
            CallSession::Attached | CallSession::Ended { .. } => CallSession::Ended { reason, at },
        }
    }

    fn heard(self, at: Timestamp) -> Self {
        match self {
            CallSession::Ended {
                reason,
                at: ended_at,
            } if at > ended_at && reason.end_kind() == EndKind::Drop => CallSession::Attached,
            CallSession::Attached | CallSession::Ended { .. } => self,
        }
    }
}

/// The end an idle end settles to (decision 55): the newest end its sessions reported, when it
/// is at or after the newest line of every session with no end. A session with no end that spoke
/// after that end kept the meeting going, so the guess stands. No window applies: a sibling that
/// outlived a `left` by any time and then died is a drop, not the `left`.
///
/// `ends` are the call's session ends; `unended_last_lines` the newest line time of each session
/// with no end.
#[must_use]
pub fn idle_settle_end(
    ends: &[(CallEndReason, Timestamp)],
    unended_last_lines: &[Timestamp],
) -> Option<(CallEndReason, Timestamp)> {
    let newest = super::latest_session_end(ends)?;
    unended_last_lines
        .iter()
        .all(|last_line| *last_line <= newest.1)
        .then_some(newest)
}
