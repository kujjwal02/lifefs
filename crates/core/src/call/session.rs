//! One session of a call (a Meet tab, a huddle window) and whether it still holds its call, as
//! its own lines say. The call's end is decided from its sessions' ends.
//!
//! The session has no transitions table: each move is caused by one stored line of the session,
//! kept in `call_lines`, or by a call event kept in `call_transitions` (a rejoin, a tray Stop).
//! Replaying those rebuilds it. A new session starts `Attached`; every move after that is a
//! method here, and the store only reads and writes the row.

use jiff::{SignedDuration, Timestamp};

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
            | CallLine::PauseRequested
            | CallLine::ResumeRequested => self.heard(at),
            // A title says nothing of the session: an old build sent it whenever Meet named
            // the call.
            CallLine::Titled { .. } | CallLine::Unrecognised => self,
        }
    }

    /// The session after a later line of it opened a new call and moved it there. It holds the
    /// new call, whatever end it had in the old one, so the move needs no read of it.
    #[must_use]
    pub const fn relinked() -> Self {
        CallSession::Attached
    }

    /// The session after another session rejoined its call, undoing the call's drop end
    /// (`reason` at `ended_at`). An attached session whose newest line, at `last_line_at`, is not
    /// after that end was silent through the drop, so it died unseen: it takes the drop as its
    /// end and holds the call no longer. A later line of it attaches it again, by
    /// [`after_line`](Self::after_line). An ended session keeps its own end.
    #[must_use]
    pub fn after_sibling_rejoin(
        self,
        last_line_at: Timestamp,
        reason: CallEndReason,
        ended_at: Timestamp,
    ) -> Self {
        match (self, reason.end_kind()) {
            // Only a drop end rejoins, so a deliberate one moves nothing.
            (CallSession::Attached, EndKind::Drop) if last_line_at <= ended_at => {
                CallSession::Ended {
                    reason,
                    at: ended_at,
                }
            }
            (
                CallSession::Attached | CallSession::Ended { .. },
                EndKind::Drop | EndKind::Deliberate,
            ) => self,
        }
    }

    /// The session after the tray stopped its call at `at`. The stop is its end, so a line it
    /// sends before it hears of the stop opens no new call. A drop end gives way to the stop, so
    /// a tab that dropped, never heard the stop and comes back stays out of a new call. A
    /// deliberate end of its own stands, as [`after_line`](Self::after_line) keeps it.
    #[must_use]
    pub fn after_tray_stop(self, at: Timestamp) -> Self {
        let stopped = CallSession::Ended {
            reason: CallEndReason::UserStopped,
            at,
        };
        match self {
            CallSession::Attached => stopped,
            CallSession::Ended { reason, .. } => match reason.end_kind() {
                EndKind::Drop => stopped,
                EndKind::Deliberate => self,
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

/// One session of a call as the split sees it: its first and newest line, by capture time, and
/// its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionSpan {
    pub first_line_at: Timestamp,
    pub last_line_at: Timestamp,
    pub session: CallSession,
}

impl SessionSpan {
    /// Whether the session may have been in the meeting after `at`. An end counts no later than
    /// the session's newest line, so a tab's own trailing `page_unload` does not keep it there.
    /// An attached session heard within `live_window` before `at` may still be there, as the
    /// hold rule reads it: its next heartbeat has not arrived yet.
    fn outlived(self, at: Timestamp, live_window: SignedDuration) -> bool {
        match self.session {
            CallSession::Attached => self.last_line_at > at - live_window,
            CallSession::Ended { at: ended_at, .. } => ended_at.min(self.last_line_at) > at,
        }
    }

    /// The session's own deliberate end, when it was in the meeting by then.
    fn deliberate_end(self) -> Option<Timestamp> {
        match self.session {
            CallSession::Ended { reason, at } => match reason.end_kind() {
                EndKind::Deliberate if self.first_line_at <= at => Some(at),
                EndKind::Deliberate | EndKind::Drop => None,
            },
            CallSession::Attached => None,
        }
    }
}

/// Where the next meeting with the same key starts inside one call (decision 55): the earliest
/// deliberate session end that no session from before it outlived, with a session that started
/// after it. That end ended its meeting; the sessions that started after it are the next
/// meeting, which joined only because the end arrived late. None when the call holds one
/// meeting. `live_window` is [`CallLimits::sibling_live_window`](super::CallLimits).
///
/// It reads the sessions as stored now, and a split is not undone: a sibling silent for longer
/// than `live_window` whose backlog arrives after the split does not bring the next meeting back.
#[must_use]
pub fn meeting_boundary(spans: &[SessionSpan], live_window: SignedDuration) -> Option<Timestamp> {
    let mut deliberate_ends: Vec<Timestamp> = spans
        .iter()
        .filter_map(|span| span.deliberate_end())
        .collect();
    deliberate_ends.sort_unstable();
    deliberate_ends.into_iter().find(|&end| {
        let has_next_meeting = spans.iter().any(|span| span.first_line_at > end);
        let was_left = spans
            .iter()
            .filter(|span| span.first_line_at <= end)
            .all(|span| !span.outlived(end, live_window));
        has_next_meeting && was_left
    })
}
