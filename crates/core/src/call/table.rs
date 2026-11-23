//! Every legal move of a [`Call`](super::Call). [`step`](super::step) rejects a move missing from
//! this table, and the dev inspector and docs draw the state diagram from it.

use super::{CallEventKind as E, CallState as S};

/// One legal move: in state `from`, event `event` may lead to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallTransitionRule {
    pub from: S,
    pub event: E,
    pub to: S,
}

const fn rule(from: S, event: E, to: S) -> CallTransitionRule {
    CallTransitionRule { from, event, to }
}

pub const CALL_TRANSITIONS: &[CallTransitionRule] = &[
    // Chat, health and heartbeat lines keep the call alive but do not show captions arrive.
    rule(S::Detected, E::Heard, S::Detected),
    rule(S::Detected, E::Heard, S::Recording),
    rule(S::Recording, E::Heard, S::Recording),
    rule(S::Paused, E::Heard, S::Paused),
    rule(S::Detected, E::PauseRequested, S::Paused),
    rule(S::Recording, E::PauseRequested, S::Paused),
    // No line has arrived since the resume, so the call waits for one again.
    rule(S::Paused, E::ResumeRequested, S::Detected),
    rule(S::Detected, E::SourceEnded, S::Ended),
    rule(S::Recording, E::SourceEnded, S::Ended),
    rule(S::Paused, E::SourceEnded, S::Ended),
    rule(S::Detected, E::IdleChecked, S::Ended),
    rule(S::Recording, E::IdleChecked, S::Ended),
    rule(S::Paused, E::IdleChecked, S::Ended),
    rule(S::Detected, E::UserStopped, S::Ended),
    rule(S::Recording, E::UserStopped, S::Ended),
    rule(S::Paused, E::UserStopped, S::Ended),
    // A rejoin or a late line keeps the call's id, so one meeting stays one call. The table names states, not
    // end reasons: `step` refuses this move after a `user_stopped` end, and the next join
    // starts a new call.
    rule(S::Ended, E::Rejoined, S::Detected),
    // A drop end settles to a more precise reason that arrives later; `step` refuses it after a
    // deliberate end, and for a reason that knows no more.
    rule(S::Ended, E::SourceEnded, S::Ended),
    // A user Stop settles a drop end the same way. Any other end takes the Stop at its own end
    // time; only a second Stop is refused.
    rule(S::Ended, E::UserStopped, S::Ended),
    rule(S::Detected, E::SessionStartedAfterSilence, S::Ended),
    rule(S::Recording, E::SessionStartedAfterSilence, S::Ended),
    rule(S::Paused, E::SessionStartedAfterSilence, S::Ended),
    // A split moves lines out and changes no state: it only pulls the last heard time, or an
    // idle end, back to the call's own newest line.
    rule(S::Detected, E::NextMeetingSplit, S::Detected),
    rule(S::Recording, E::NextMeetingSplit, S::Recording),
    rule(S::Paused, E::NextMeetingSplit, S::Paused),
    rule(S::Ended, E::NextMeetingSplit, S::Ended),
];

/// Whether the table holds the move.
pub(super) fn is_legal(from: S, event: E, to: S) -> bool {
    CALL_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(from, event, to))
}
