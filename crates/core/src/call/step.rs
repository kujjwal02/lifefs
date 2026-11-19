//! The pure transition function for [`Call`]. No IO, no clock: time comes in with the event.

use jiff::Timestamp;

use super::table::is_legal;
use super::{
    CallEndReason, CallEvent, CallEventKind, CallLimits, CallSignal, CallState, LineIntake,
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

/// Why `step` refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallRejection {
    #[error("the transition table has no such move")]
    NotInTable,
    #[error("the call was heard or received a line less than the idle limit ago")]
    NotIdleYet,
    /// The call's lines cannot reach the store now: the server could not sweep, or the user
    /// paused the call's source. Its lines wait in the extension, the host or the outbox.
    #[error("the call's lines cannot reach the store now")]
    IntakeInterrupted,
    /// The call's lines could reach the store for less than the idle limit, after the server's
    /// start, a store outage or a source resume. Lines held meanwhile may still be on their way.
    #[error("the call's lines could reach the store for less than the idle limit")]
    IntakeRecentlyOpened,
    #[error("the call ended longer ago than the rejoin window")]
    RejoinWindowClosed,
    /// The user stopped the call on purpose, so the next join starts a new call.
    #[error("the user stopped the call, so a rejoin starts a new call")]
    StoppedByUser,
}

/// Applies `event` to `current` and returns the state to write. The caller writes it and one
/// transition row in the same transaction.
///
/// # Errors
/// Returns [`CallTransitionError`] when the move is missing from
/// [`CALL_TRANSITIONS`](super::CALL_TRANSITIONS), an idle check comes while the call's
/// [`LineIntake`] is interrupted or before [`CallLimits::idle_timeout`] has passed since the newest line or
/// since the intake opened, or a
/// rejoin comes after [`CallLimits::rejoin_window`] or after a `user_stopped` end.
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
        CallEvent::SourceEnded { reason, at } => end(current, (*reason).into(), *at),
        CallEvent::IdleChecked {
            at,
            last_received_at,
            intake,
        } => {
            let last_heard_at = open_last_heard(current)?;
            match intake {
                LineIntake::Interrupted => return Err(CallRejection::IntakeInterrupted),
                LineIntake::OpenSince { since }
                    if at.duration_since(*since) < limits.idle_timeout() =>
                {
                    return Err(CallRejection::IntakeRecentlyOpened);
                }
                LineIntake::OpenSince { .. } => {}
            }
            let is_heard_recently = at.duration_since(last_heard_at) < limits.idle_timeout();
            let is_received_recently = at.duration_since(*last_received_at) < limits.idle_timeout();
            if is_heard_recently || is_received_recently {
                return Err(CallRejection::NotIdleYet);
            }
            end(current, CallEndReason::Idle, *at)
        }
        CallEvent::UserStopped { at } => end(current, CallEndReason::UserStopped, *at),
        CallEvent::Rejoined { at } => {
            let Call::Ended { reason, ended_at } = current else {
                return Err(CallRejection::NotInTable);
            };
            if *reason == CallEndReason::UserStopped {
                return Err(CallRejection::StoppedByUser);
            }
            if at.duration_since(*ended_at) > limits.rejoin_window() {
                return Err(CallRejection::RejoinWindowClosed);
            }
            Ok(Call::detected(*at))
        }
    }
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

fn end(current: &Call, reason: CallEndReason, at: Timestamp) -> Result<Call, CallRejection> {
    open_last_heard(current)?;
    Ok(Call::Ended {
        reason,
        ended_at: at,
    })
}

fn open_last_heard(current: &Call) -> Result<Timestamp, CallRejection> {
    match current {
        Call::Detected { last_heard_at }
        | Call::Recording { last_heard_at }
        | Call::Paused { last_heard_at } => Ok(*last_heard_at),
        Call::Ended { .. } => Err(CallRejection::NotInTable),
    }
}
