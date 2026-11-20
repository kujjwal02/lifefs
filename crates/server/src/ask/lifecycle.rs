//! A turn's task from its first state change to its last: open the turn, run it in a child
//! task, then step the chat out of `Running` and send the last event.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::{ChatId, ChatTurn, ChatTurnEvent};
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use super::chat_port::{ChatStepKind, ChatStore, ChatTurnChange, NewChatStep};
use super::event::{AskEvent, AskFailure};
use super::turn::{TurnEnd, TurnScope, run_turn};
use super::{AskService, TurnRefusal, store_refusal};
use crate::app::AppState;

/// How long the last event waits for a slow reader. The turn is over; only the event is lost.
const LAST_EVENT_WAIT: Duration = Duration::from_secs(10);
const END_RETRY_FIRST_WAIT: Duration = Duration::from_millis(200);
const END_RETRY_MAX_WAIT: Duration = Duration::from_secs(30);
/// About 2 minutes of waits. After them the chat stays open in the store: the next start or
/// stop of the chat, or the next server start, ends it.
const END_ATTEMPT_COUNT: u32 = 10;

/// What a turn's task starts with.
pub struct TurnStart {
    pub service: Arc<AskService>,
    pub app: AppState,
    pub chat: ChatId,
    pub question: String,
    pub events: mpsc::Sender<AskEvent>,
    pub cancelled: CancellationToken,
    /// Held until the turn ends, so at most `MAX_RUNNING_TURNS` run.
    pub slot: OwnedSemaphorePermit,
}

/// The turn's task. The turn runs in a child task, so a panic in it still ends the turn.
pub async fn supervise(start: TurnStart) {
    let TurnStart {
        service,
        app,
        chat,
        question,
        events,
        cancelled,
        slot,
    } = start;
    let child = tokio::spawn(
        open_and_run(
            Arc::clone(&service),
            app,
            chat,
            question,
            events.clone(),
            cancelled,
        )
        .in_current_span(),
    );
    let end = child.await.unwrap_or(TurnEnd::Failed(AskFailure::Panicked));
    let last_event = end_turn(&service, chat, end).await;
    drop(slot);
    // A closed stream means the client left; a stalled one loses only this event.
    let _sent = tokio::time::timeout(LAST_EVENT_WAIT, events.send(last_event)).await;
}

async fn open_and_run(
    service: Arc<AskService>,
    app: AppState,
    chat: ChatId,
    question: String,
    events: mpsc::Sender<AskEvent>,
    cancelled: CancellationToken,
) -> TurnEnd {
    let runner = match service.settings.settings().await {
        Ok(settings) => match service.runners.for_settings(&settings) {
            Ok(runner) => runner,
            Err(failure) => return TurnEnd::NotStarted(failure),
        },
        Err(_unreadable) => return TurnEnd::NotStarted(AskFailure::Settings),
    };
    let chats = service.chats.as_ref();
    match open_turn(chats, chat).await {
        Ok(()) => {}
        Err(TurnRefusal::NoChat | TurnRefusal::WrongState(_) | TurnRefusal::Busy) => {
            return TurnEnd::NotStarted(AskFailure::ChatChanged);
        }
        // `TurnStarted` may have committed before the error, so the end steps the chat out of
        // `Running`; a refusal there means it never left `Idle`.
        Err(TurnRefusal::Store) => return TurnEnd::Failed(AskFailure::Store),
    }
    let question_step = json!({ "text": question });
    let step = NewChatStep {
        kind: ChatStepKind::Question,
        body: &question_step,
        named_meetings: &[],
    };
    if let Err(error) = chats.append_step(chat, step).await {
        let _refusal = store_refusal(error);
        return TurnEnd::Failed(AskFailure::Store);
    }
    let scope = TurnScope {
        runner,
        app,
        chats: Arc::clone(&service.chats),
        chat,
        events,
        cancelled,
    };
    run_turn(&scope).await
}

/// Steps the chat to `Running`. This task holds the chat's entry in the `running` map, so a
/// turn the store shows open is one no task runs: it is ended first.
async fn open_turn(chats: &dyn ChatStore, chat: ChatId) -> Result<(), TurnRefusal> {
    let orphan_end = match chats.turn(chat).await.map_err(store_refusal)? {
        Some(ChatTurn::Running) => Some(ChatTurnEvent::TurnFailed),
        Some(ChatTurn::Cancelling) => Some(ChatTurnEvent::CancelCompleted),
        Some(ChatTurn::Idle | ChatTurn::Failed) => None,
        None => return Err(TurnRefusal::NoChat),
    };
    if let Some(event) = orphan_end {
        apply(chats, chat, event).await?;
    }
    apply(chats, chat, ChatTurnEvent::TurnStarted)
        .await
        .map(|_running| ())
}

/// Steps the chat out of `Running`, retrying a store error, and only then frees the chat's
/// entry in the `running` map. Returns the event that ends the stream.
async fn end_turn(service: &AskService, chat: ChatId, end: TurnEnd) -> AskEvent {
    let chats = service.chats.as_ref();
    let (turn_events, last_event, failure): (&[ChatTurnEvent], AskEvent, Option<AskFailure>) =
        match end {
            TurnEnd::Completed {
                citations,
                dropped_citation_count,
            } => (
                &[ChatTurnEvent::TurnCompleted],
                AskEvent::MessageEnd {
                    citations,
                    dropped_citation_count,
                },
                None,
            ),
            TurnEnd::Cancelled => (
                &[
                    ChatTurnEvent::CancelRequested,
                    ChatTurnEvent::CancelCompleted,
                ],
                AskEvent::Error {
                    code: "cancelled".to_owned(),
                    message: "The turn was stopped.".to_owned(),
                },
                None,
            ),
            TurnEnd::Failed(failure) => {
                log_turn_failed(chat, failure);
                (
                    &[ChatTurnEvent::TurnFailed],
                    failure_event(failure),
                    Some(failure),
                )
            }
            TurnEnd::NotStarted(failure) => {
                log_turn_failed(chat, failure);
                (&[], failure_event(failure), None)
            }
        };
    let mut stored = EndStored::Changed;
    for event in turn_events {
        stored = apply_until_stored(chats, chat, *event).await;
        match stored {
            EndStored::Changed => {}
            // The next event would be refused or wait again; the repair paths end the chat.
            EndStored::Refused | EndStored::Abandoned => break,
        }
    }
    // Only a turn that reached `Failed` gets its failure step, so a turn that never left `Idle`
    // has none.
    if let (Some(failure), EndStored::Changed) = (failure, stored) {
        record_failure(chats, chat, failure).await;
    }
    service.running.lock().await.remove(&chat);
    last_event
}

/// What [`apply_until_stored`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndStored {
    Changed,
    /// The state does not take the event.
    Refused,
    /// The store failed on every try.
    Abandoned,
}

fn failure_event(failure: AskFailure) -> AskEvent {
    AskEvent::Error {
        code: failure.kind().to_owned(),
        message: failure.message(),
    }
}

/// Applies one end event. A store error is retried with a doubling wait, up to
/// [`END_ATTEMPT_COUNT`] tries; a refusal is logged once, since the state no longer takes the
/// event.
async fn apply_until_stored(
    chats: &dyn ChatStore,
    chat: ChatId,
    event: ChatTurnEvent,
) -> EndStored {
    let mut wait = END_RETRY_FIRST_WAIT;
    for _ in 0..END_ATTEMPT_COUNT {
        match chats.apply_turn_event(chat, event).await {
            Ok(ChatTurnChange::Changed(turn)) => {
                log_transition(chat, turn);
                return EndStored::Changed;
            }
            Ok(ChatTurnChange::Refused(_) | ChatTurnChange::NoChat) => {
                log_end_refused(chat, event);
                return EndStored::Refused;
            }
            Err(error) => {
                let _refusal = store_refusal(error);
                tokio::time::sleep(wait).await;
                wait = wait.saturating_mul(2).min(END_RETRY_MAX_WAIT);
            }
        }
    }
    log_end_abandoned(chat, event);
    EndStored::Abandoned
}

/// Stores a `failure` step with the failure's kind. A store error here is logged only: the
/// turn's state change still follows.
pub async fn record_failure(chats: &dyn ChatStore, chat: ChatId, failure: AskFailure) {
    let body = json!({ "kind": failure.kind() });
    let step = NewChatStep {
        kind: ChatStepKind::Failure,
        body: &body,
        named_meetings: &[],
    };
    if let Err(error) = chats.append_step(chat, step).await {
        let _refusal = store_refusal(error);
    }
}

pub async fn apply(
    chats: &dyn ChatStore,
    chat: ChatId,
    event: ChatTurnEvent,
) -> Result<ChatTurn, TurnRefusal> {
    match chats.apply_turn_event(chat, event).await {
        Ok(ChatTurnChange::Changed(turn)) => {
            log_transition(chat, turn);
            Ok(turn)
        }
        Ok(ChatTurnChange::Refused(refusal)) => Err(TurnRefusal::WrongState(refusal.current)),
        Ok(ChatTurnChange::NoChat) => Err(TurnRefusal::NoChat),
        Err(error) => Err(store_refusal(error)),
    }
}

pub fn log_transition(chat: ChatId, turn: ChatTurn) {
    let to: &'static str = turn.into();
    tracing::info!(
        chat.id = %chat,
        lifecycle.name = "chat_turn",
        lifecycle.to = to,
        "chat turn changed"
    );
}

pub fn log_recovered(chat_count: usize) {
    tracing::info!(
        chat.count = chat_count,
        "chat turns a server stop left open were ended"
    );
}

fn log_turn_failed(chat: ChatId, failure: AskFailure) {
    tracing::warn!(chat.id = %chat, error.kind = failure.kind(), "chat turn failed");
}

fn log_end_refused(chat: ChatId, event: ChatTurnEvent) {
    let event: &'static str = event.into();
    tracing::error!(
        chat.id = %chat,
        lifecycle.name = "chat_turn",
        lifecycle.event = event,
        error.kind = "chat_turn_end_refused",
        "chat turn end was refused"
    );
}

fn log_end_abandoned(chat: ChatId, event: ChatTurnEvent) {
    let event: &'static str = event.into();
    tracing::error!(
        chat.id = %chat,
        lifecycle.name = "chat_turn",
        lifecycle.event = event,
        error.kind = "chat_turn_end_abandoned",
        "chat turn end was not stored; the chat stays open until it is repaired"
    );
}
