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

/// An event the current state does not accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("chat turn in state {current} does not accept event {event}")]
pub struct ChatTurnError {
    pub current: ChatTurn,
    pub event: ChatTurnEvent,
}

/// Every allowed transition as (from, event, to).
pub const CHAT_TURN_TRANSITIONS: &[(ChatTurn, ChatTurnEvent, ChatTurn)] = &[
    (
        ChatTurn::Idle,
        ChatTurnEvent::TurnStarted,
        ChatTurn::Running,
    ),
    (
        ChatTurn::Failed,
        ChatTurnEvent::TurnStarted,
        ChatTurn::Running,
    ),
    (
        ChatTurn::Running,
        ChatTurnEvent::TurnCompleted,
        ChatTurn::Idle,
    ),
    (
        ChatTurn::Running,
        ChatTurnEvent::TurnFailed,
        ChatTurn::Failed,
    ),
    (
        ChatTurn::Running,
        ChatTurnEvent::CancelRequested,
        ChatTurn::Cancelling,
    ),
    (
        ChatTurn::Cancelling,
        ChatTurnEvent::CancelCompleted,
        ChatTurn::Idle,
    ),
    // The agent can finish or fail before the cancel request reaches it. The owner asked to
    // stop, so neither outcome is shown as a failure.
    (
        ChatTurn::Cancelling,
        ChatTurnEvent::TurnCompleted,
        ChatTurn::Idle,
    ),
    (
        ChatTurn::Cancelling,
        ChatTurnEvent::TurnFailed,
        ChatTurn::Idle,
    ),
];

/// # Errors
/// Returns [`ChatTurnError`] when `current` does not accept `event`.
pub fn chat_step(current: &ChatTurn, event: &ChatTurnEvent) -> Result<ChatTurn, ChatTurnError> {
    CHAT_TURN_TRANSITIONS
        .iter()
        .find(|(from, accepted, _)| from == current && accepted == event)
        .map(|(_, _, next)| *next)
        .ok_or(ChatTurnError {
            current: *current,
            event: *event,
        })
}
