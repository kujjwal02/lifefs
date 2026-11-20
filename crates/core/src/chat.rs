//! The lifecycle of the current turn of one Ask chat. A chat runs at most one turn at a time.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// What a chat's current turn does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum ChatTurn {
    /// No turn runs. The chat accepts a question.
    Idle,
    /// The agent answers.
    Running,
    /// The owner asked to stop. The agent has not stopped yet.
    Cancelling,
    /// The last turn failed. The chat accepts a new question.
    Failed,
}

impl ClosedSet for ChatTurn {
    const FIELD: &'static str = "chat_turn";
}

/// What happened to a chat's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum ChatTurnEvent {
    /// The owner sent a question.
    TurnStarted,
    /// The agent sent its last message.
    TurnCompleted,
    /// The agent or its tools returned an error.
    TurnFailed,
    /// The owner asked to stop the turn.
    CancelRequested,
    /// The agent stopped after a cancel request.
    CancelCompleted,
}

impl ClosedSet for ChatTurnEvent {
    const FIELD: &'static str = "chat_turn_event";
}

/// An event the current state does not accept. Names the state, the event and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("chat turn in state {current} does not accept event {event}: {reason}")]
pub struct ChatTurnError {
    pub current: ChatTurn,
    pub event: ChatTurnEvent,
    pub reason: ChatTurnRejection,
}

/// Why [`chat_step`] refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChatTurnRejection {
    #[error("the transition table has no such move")]
    NotInTable,
    /// A chat runs at most one turn at a time.
    #[error("a turn runs already")]
    TurnRunning,
    #[error("no turn runs")]
    NoTurnRuns,
    #[error("no cancel was requested")]
    NoCancelRequested,
}

/// One legal move: in state `from`, event `event` leads to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChatTurnTransitionRule {
    from: ChatTurn,
    event: ChatTurnEvent,
    to: ChatTurn,
}

const fn rule(from: ChatTurn, event: ChatTurnEvent, to: ChatTurn) -> ChatTurnTransitionRule {
    ChatTurnTransitionRule { from, event, to }
}

/// Every legal move. [`chat_step`] rejects a move missing from this table.
const CHAT_TURN_TRANSITIONS: &[ChatTurnTransitionRule] = {
    use ChatTurn as S;
    use ChatTurnEvent as E;
    &[
        rule(S::Idle, E::TurnStarted, S::Running),
        rule(S::Failed, E::TurnStarted, S::Running),
        rule(S::Running, E::TurnCompleted, S::Idle),
        rule(S::Running, E::TurnFailed, S::Failed),
        rule(S::Running, E::CancelRequested, S::Cancelling),
        // A second click on Stop, or a cancel that races the turn's end: nothing is left to stop,
        // so the cancel changes nothing and is no error.
        rule(S::Cancelling, E::CancelRequested, S::Cancelling),
        rule(S::Idle, E::CancelRequested, S::Idle),
        rule(S::Failed, E::CancelRequested, S::Failed),
        rule(S::Cancelling, E::CancelCompleted, S::Idle),
        // The agent can finish or fail before the cancel request reaches it. The owner asked to
        // stop, so neither outcome is shown as a failure.
        rule(S::Cancelling, E::TurnCompleted, S::Idle),
        rule(S::Cancelling, E::TurnFailed, S::Idle),
    ]
};

/// # Errors
/// Returns [`ChatTurnError`] when `current` does not accept `event`, with the reason.
pub fn chat_step(current: &ChatTurn, event: &ChatTurnEvent) -> Result<ChatTurn, ChatTurnError> {
    let refuse = |reason| ChatTurnError {
        current: *current,
        event: *event,
        reason,
    };
    let next = propose(*current, *event).map_err(refuse)?;
    let is_legal = CHAT_TURN_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(*current, *event, next));
    if !is_legal {
        return Err(refuse(ChatTurnRejection::NotInTable));
    }
    Ok(next)
}

fn propose(current: ChatTurn, event: ChatTurnEvent) -> Result<ChatTurn, ChatTurnRejection> {
    use ChatTurn as S;
    use ChatTurnEvent as E;
    use ChatTurnRejection as R;
    match event {
        E::TurnStarted => match current {
            S::Idle | S::Failed => Ok(S::Running),
            S::Running | S::Cancelling => Err(R::TurnRunning),
        },
        E::TurnCompleted => match current {
            S::Running | S::Cancelling => Ok(S::Idle),
            S::Idle | S::Failed => Err(R::NoTurnRuns),
        },
        E::TurnFailed => match current {
            S::Running => Ok(S::Failed),
            S::Cancelling => Ok(S::Idle),
            S::Idle | S::Failed => Err(R::NoTurnRuns),
        },
        E::CancelRequested => match current {
            S::Running | S::Cancelling => Ok(S::Cancelling),
            S::Idle | S::Failed => Ok(current),
        },
        E::CancelCompleted => match current {
            S::Cancelling => Ok(S::Idle),
            S::Idle | S::Running | S::Failed => Err(R::NoCancelRequested),
        },
    }
}
