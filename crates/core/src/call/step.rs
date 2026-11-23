//! The pure transition function for [`Call`]. No IO, no clock: time comes in with the event.

use jiff::Timestamp;
use strum::IntoStaticStr;

use super::table::is_legal;
use super::{
    CallEndReason, CallEvent, CallEventKind, CallLimits, CallSignal, CallState, EndKind, LineIntake,
};
use crate::Call;

/// An event that does not apply to the call as it stands. Names the state and the event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("call event {event} is not legal in state {from}: {reason}")]
pub struct CallTransitionError {
    pub from: CallState,
    pub event: CallEventKind,
    pub reason: CallRejection,
}

/// Why `step` refused an event. `code` is the snake case name, for the `error.kind` log field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum CallRejection {
    #[error("the transition table has no such move")]
    NotInTable,
    #[error("the call was heard or received a line less than the idle limit ago")]
    NotIdleYet,
    /// The call's lines cannot reach the store now: the server could not sweep. Its lines wait
    /// in the extension, the host or the outbox.
    #[error("the call's lines cannot reach the store now")]
    IntakeInterrupted,
    /// The call's lines could reach the store for less than the idle limit, after the server's
    /// start or a store outage. Lines held meanwhile may still be on their way.
    #[error("the call's lines could reach the store for less than the idle limit")]
    IntakeRecentlyOpened,
    #[error("the call ended longer ago than the rejoin window")]
    RejoinWindowClosed,
    /// The call ended on purpose, so the next join starts a new call and its end is final.
    #[error("the call ended on purpose, so a rejoin starts a new call and the end is final")]
    EndedDeliberately,
    /// A later end of an ended call knows no more than its stored reason.
    #[error("the end reason is no more precise than the stored one")]
    EndNoMorePrecise,
}

impl CallRejection {
    /// The closed name of the rejection, such as `end_no_more_precise`.
    #[must_use]
    pub fn code(self) -> &'static str {
        self.into()
    }
}

/// Applies `event` to `current` and returns the state to write. The caller writes it and one
/// transition row in the same transaction.
///
/// # Errors
/// Returns [`CallTransitionError`] when the move is missing from
/// [`CALL_TRANSITIONS`](super::CALL_TRANSITIONS), an idle check comes while the call's
/// [`LineIntake`] is interrupted or before [`CallLimits::idle_timeout`] has passed since the newest line or
/// since the intake opened, or a
/// rejoin comes after [`CallLimits::rejoin_window`] or after a deliberate end.
pub fn step(
    current: &Call,
    event: &CallEvent,
    limits: CallLimits,
) -> Result<Call, CallTransitionError> {
    let refuse = |reason| CallTransitionError {
        from: current.kind(),
        event: event.kind(),
        reason,
    };
    let next = propose(current, event, limits).map_err(refuse)?;
    if !is_legal(current.kind(), event.kind(), next.kind()) {
        return Err(refuse(CallRejection::NotInTable));
    }
    Ok(next)
}

fn propose(current: &Call, event: &CallEvent, limits: CallLimits) -> Result<Call, CallRejection> {
    match event {
        CallEvent::Heard { signal, at } => heard(current, *signal, *at),
        CallEvent::PauseRequested { at } => {
            let last_heard_at = open_last_heard(current)?;
            Ok(Call::Paused {
                last_heard_at: last_heard_at.max(*at),
            })
        }
        CallEvent::ResumeRequested { at } => {
            let Call::Paused { last_heard_at } = current else {
                return Err(CallRejection::NotInTable);
            };
            Ok(Call::Detected {
                last_heard_at: (*last_heard_at).max(*at),
            })
        }
        CallEvent::SourceEnded { reason, at } => end(current, (*reason).into(), *at, limits),
        CallEvent::IdleChecked {
            at,
            last_received_at,
            intake,
        } => idle_checked(current, *at, *last_received_at, *intake, limits),
        CallEvent::UserStopped { at } => end(current, CallEndReason::UserStopped, *at, limits),
        CallEvent::SessionStartedAfterSilence { at } => started_after_silence(current, *at, limits),
        CallEvent::NextMeetingSplit { last_line_at } => {
            Ok(next_meeting_split(current, *last_line_at))
        }
        CallEvent::Rejoined { at } => {
            let Call::Ended { reason, ended_at } = current else {
                return Err(CallRejection::NotInTable);
            };
            match reason.end_kind() {
                EndKind::Drop => {}
                EndKind::Deliberate => return Err(CallRejection::EndedDeliberately),
            }
            if at.duration_since(*ended_at) > limits.rejoin_window() {
                return Err(CallRejection::RejoinWindowClosed);
            }
            Ok(Call::detected(*at))
        }
    }
}

fn idle_checked(
    current: &Call,
    at: Timestamp,
    last_received_at: Timestamp,
    intake: LineIntake,
    limits: CallLimits,
) -> Result<Call, CallRejection> {
    let last_heard_at = open_last_heard(current)?;
    match intake {
        LineIntake::Interrupted => return Err(CallRejection::IntakeInterrupted),
        LineIntake::OpenSince { since } if at.duration_since(since) < limits.idle_timeout() => {
            return Err(CallRejection::IntakeRecentlyOpened);
        }
        LineIntake::OpenSince { .. } => {}
    }
    let is_heard_recently = at.duration_since(last_heard_at) < limits.idle_timeout();
    let is_received_recently = at.duration_since(last_received_at) < limits.idle_timeout();
    if is_heard_recently || is_received_recently {
        return Err(CallRejection::NotIdleYet);
    }
    // The call went quiet at its last line, not when the sweep looked: a late sweep must not
    // move the end, and with it the rejoin and settle windows.
    Ok(Call::Ended {
        reason: CallEndReason::Idle,
        ended_at: last_heard_at,
    })
}

/// A new session's start finds the call silent for the idle limit: it ends `Idle` at its last
/// line, not at the start, since nothing was heard after that line.
fn started_after_silence(
    current: &Call,
    at: Timestamp,
    limits: CallLimits,
) -> Result<Call, CallRejection> {
    let last_heard_at = open_last_heard(current)?;
    if at.duration_since(last_heard_at) < limits.idle_timeout() {
        return Err(CallRejection::NotIdleYet);
    }
    Ok(Call::Ended {
        reason: CallEndReason::Idle,
        ended_at: last_heard_at,
    })
}

/// Late or reordered events never move the idle clock back.
fn heard(current: &Call, signal: CallSignal, at: Timestamp) -> Result<Call, CallRejection> {
    let shows_live_call = match signal {
        CallSignal::Caption | CallSignal::Roster => true,
        CallSignal::Chat | CallSignal::Health | CallSignal::Heartbeat => false,
    };
    match current {
        Call::Detected { last_heard_at } if shows_live_call => Ok(Call::Recording {
            last_heard_at: (*last_heard_at).max(at),
        }),
        Call::Detected { last_heard_at } => Ok(Call::Detected {
            last_heard_at: (*last_heard_at).max(at),
        }),
        Call::Recording { last_heard_at } => Ok(Call::Recording {
            last_heard_at: (*last_heard_at).max(at),
        }),
        Call::Paused { last_heard_at } => Ok(Call::Paused {
            last_heard_at: (*last_heard_at).max(at),
        }),
        Call::Ended { .. } => Err(CallRejection::NotInTable),
    }
}

/// The call once the next meeting's lines left it. A time only moves back, never forward. A
/// deliberate or source end keeps its time: a session said it.
fn next_meeting_split(current: &Call, last_line_at: Timestamp) -> Call {
    match *current {
        Call::Detected { last_heard_at } => Call::Detected {
            last_heard_at: last_heard_at.min(last_line_at),
        },
        Call::Recording { last_heard_at } => Call::Recording {
            last_heard_at: last_heard_at.min(last_line_at),
        },
        Call::Paused { last_heard_at } => Call::Paused {
            last_heard_at: last_heard_at.min(last_line_at),
        },
        Call::Ended {
            reason: CallEndReason::Idle,
            ended_at,
        } => Call::Ended {
            reason: CallEndReason::Idle,
            ended_at: ended_at.min(last_line_at),
        },
        Call::Ended { reason, ended_at } => Call::Ended { reason, ended_at },
    }
}

/// Ends an open call, or settles an ended one. Sources and the server do not share an order:
/// the server's idle guess, the worker's `page_unload` and the tab's `left` reach the store in any
/// order, so a drop is provisional and the most precise reason wins, at its own capture time.
fn end(
    current: &Call,
    reason: CallEndReason,
    at: Timestamp,
    limits: CallLimits,
) -> Result<Call, CallRejection> {
    let settled = Call::Ended {
        reason,
        ended_at: at,
    };
    let (stored, ended_at) = match current {
        Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => return Ok(settled),
        Call::Ended { reason, ended_at } => (*reason, *ended_at),
    };
    let settle = settle_end(stored, ended_at, reason, at, limits);
    match (reason, settle) {
        (_, Ok(())) => Ok(settled),
        // The first Stop stays: its time is the one the withheld text was cut at.
        (CallEndReason::UserStopped, Err(_)) if stored == CallEndReason::UserStopped => {
            Err(CallRejection::EndedDeliberately)
        }
        // Decision 104: a user Stop is always recorded. The call holds nothing said after its
        // end, so the Stop counts from the end, and the end time stays.
        (CallEndReason::UserStopped, Err(_)) => Ok(Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        }),
        (
            CallEndReason::Left
            | CallEndReason::TabClosed
            | CallEndReason::Kicked
            | CallEndReason::PageUnload
            | CallEndReason::WindowClosed
            | CallEndReason::Idle,
            Err(refused),
        ) => Err(refused),
    }
}

/// Whether a later end replaces the stored end of an ended call (decision 55).
fn settle_end(
    stored: CallEndReason,
    ended_at: Timestamp,
    reason: CallEndReason,
    at: Timestamp,
    limits: CallLimits,
) -> Result<(), CallRejection> {
    match stored.end_kind() {
        EndKind::Drop => {}
        EndKind::Deliberate => return Err(CallRejection::EndedDeliberately),
    }
    if reason.precision() <= stored.precision() {
        return Err(CallRejection::EndNoMorePrecise);
    }
    if at.duration_since(ended_at).abs() > limits.rejoin_window() {
        return Err(CallRejection::RejoinWindowClosed);
    }
    Ok(())
}

/// Of the ends a call's sessions reported, the one that decides the call's end: the newest by
/// capture time. A sibling that died earlier ends before the person who left last.
#[must_use]
pub fn latest_session_end(
    ends: &[(CallEndReason, Timestamp)],
) -> Option<(CallEndReason, Timestamp)> {
    ends.iter().copied().max_by_key(|(_, at)| *at)
}

fn open_last_heard(current: &Call) -> Result<Timestamp, CallRejection> {
    match current {
        Call::Detected { last_heard_at }
        | Call::Recording { last_heard_at }
        | Call::Paused { last_heard_at } => Ok(*last_heard_at),
        Call::Ended { .. } => Err(CallRejection::NotInTable),
    }
}
