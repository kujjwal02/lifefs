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
    // Chat and health lines keep the call alive but do not show captions arrive.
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
    rule(S::Detected, E::AppRestarted, S::Ended),
    rule(S::Recording, E::AppRestarted, S::Ended),
    rule(S::Paused, E::AppRestarted, S::Ended),
    // A rejoin keeps the call's id, so one meeting stays one call. The table names states, not
    // end reasons: `step` refuses this move after a `user_stopped` end, and the next join
    // starts a new call.
    rule(S::Ended, E::Rejoined, S::Detected),
];

/// Whether the table holds the move.
pub(super) fn is_legal(from: S, event: E, to: S) -> bool {
    CALL_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(from, event, to))
}
