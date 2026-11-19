//! Ask: chat turns over meetings. A chat runs one turn at a time (`lifefs_core::ChatTurn`); the
//! turn runs in its own task, so a client that leaves does not strand the chat in `Running`.

pub mod citations;
pub mod event;
pub mod turn;

use std::collections::HashMap;
use std::sync::Arc;

use lifefs_agents::{ClaudeCode, ClaudeModel};
use lifefs_core::{ChatTurn, ChatTurnEvent};
use lifefs_store::{ChatStepKind, ChatTurnChange, Store};
use serde_json::json;
use tokio::sync::{Mutex, OnceCell, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use self::event::{AskEvent, AskFailure};
use self::turn::{TurnEnd, TurnScope, run_turn};
use crate::app::AppState;

/// Events buffered for a slow client before the turn waits for it.
const EVENT_BUFFER_LEN: usize = 64;

/// Why a turn request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnRefusal {
    NoChat,
    /// The chat's state does not take the request: a turn already runs, or none runs to stop.
    WrongState(ChatTurn),
    Store,
}

pub struct AskService {
    chats: Store,
    runner: ClaudeCode,
    /// The stop signal of each running turn. Held across a turn's state change and its entry
    /// here, so a stop request never finds a `Running` chat without its signal.
    running: Mutex<HashMap<Uuid, CancellationToken>>,
    /// Turns a server stop left open are ended once, before the first request.
    recovered: OnceCell<()>,
}

impl AskService {
    #[must_use]
    pub fn new(chats: Store) -> Self {
        Self {
            chats,
            runner: ClaudeCode::new(ClaudeModel::default()),
            running: Mutex::new(HashMap::new()),
            recovered: OnceCell::new(),
        }
    }

    async fn recover(&self) -> Result<(), TurnRefusal> {
        self.recovered
            .get_or_try_init(|| async {
                self.chats
                    .end_interrupted_chat_turns()
                    .await
                    .map(|_ended_count| ())
            })
            .await
            .map(|_done| ())
            .map_err(store_refusal)
    }

    /// Creates an idle chat.
    ///
    /// # Errors
    /// [`TurnRefusal::Store`].
    pub async fn create_chat(&self) -> Result<Uuid, TurnRefusal> {
        self.chats.create_chat().await.map_err(store_refusal)
    }

    /// Starts a turn and returns its events. The turn runs to its end even when the receiver
    /// is dropped.
    ///
    /// # Errors
    /// [`TurnRefusal`] when the chat is unknown, already runs a turn, or the store fails.
    pub async fn start_turn(
        self: &Arc<Self>,
        app: AppState,
        chat: Uuid,
        question: &str,
    ) -> Result<mpsc::Receiver<AskEvent>, TurnRefusal> {
        self.recover().await?;
        let mut running = self.running.lock().await;
        if !running.contains_key(&chat) {
            self.end_orphaned_turn(chat).await?;
        }
        self.apply(chat, ChatTurnEvent::TurnStarted).await?;
        let question_step = json!({ "text": question });
        if let Err(error) = self
            .chats
            .append_chat_step(chat, ChatStepKind::Question, &question_step)
            .await
        {
            let refusal = store_refusal(error);
            self.apply(chat, ChatTurnEvent::TurnFailed).await?;
            return Err(refusal);
        }
        let cancelled = CancellationToken::new();
        running.insert(chat, cancelled.clone());
        drop(running);
        let (events, receiver) = mpsc::channel(EVENT_BUFFER_LEN);
        let service = Arc::clone(self);
        tokio::spawn(async move {
            let scope = TurnScope {
                runner: &service.runner,
                app: &app,
                chats: &service.chats,
                chat,
                events: &events,
                cancelled: &cancelled,
            };
            let end = run_turn(&scope).await;
            service.end_turn(chat, end, &events).await;
        });
        Ok(receiver)
    }

    /// Asks the chat's running turn to stop. A chat with no live task is stepped to `Idle`
    /// here, since no task is left to complete the cancel.
    ///
    /// # Errors
    /// [`TurnRefusal`] when the chat is unknown, runs no turn, or the store fails.
    pub async fn stop_turn(&self, chat: Uuid) -> Result<ChatTurn, TurnRefusal> {
        self.recover().await?;
        let running = self.running.lock().await;
        if let Some(cancelled) = running.get(&chat) {
            let turn = self.apply(chat, ChatTurnEvent::CancelRequested).await?;
            cancelled.cancel();
            return Ok(turn);
        }
        match self.apply(chat, ChatTurnEvent::CancelRequested).await {
            Ok(_) | Err(TurnRefusal::WrongState(ChatTurn::Cancelling)) => {
                self.apply(chat, ChatTurnEvent::CancelCompleted).await
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Ends a turn the store shows as open while no task runs it. The caller holds the
    /// `running` lock and has checked that the chat has no entry.
    async fn end_orphaned_turn(&self, chat: Uuid) -> Result<(), TurnRefusal> {
        let event = match self.chats.chat_turn(chat).await.map_err(store_refusal)? {
            Some(ChatTurn::Running) => ChatTurnEvent::TurnFailed,
            Some(ChatTurn::Cancelling) => ChatTurnEvent::CancelCompleted,
            Some(ChatTurn::Idle | ChatTurn::Failed) | None => return Ok(()),
        };
        self.apply(chat, event).await.map(|_ended| ())
    }

    async fn end_turn(&self, chat: Uuid, end: TurnEnd, events: &mpsc::Sender<AskEvent>) {
        let (turn_event, last_event) = match end {
            TurnEnd::Completed {
                citations,
                dropped_citation_count,
            } => (
                ChatTurnEvent::TurnCompleted,
                AskEvent::MessageEnd {
                    citations,
                    dropped_citation_count,
                },
            ),
            TurnEnd::Cancelled => (
                ChatTurnEvent::CancelCompleted,
                AskEvent::Error {
                    code: "cancelled".to_owned(),
                    message: "The turn was stopped.".to_owned(),
                },
            ),
            TurnEnd::Failed(failure) => {
                self.record_failure(chat, failure).await;
                (
                    ChatTurnEvent::TurnFailed,
                    AskEvent::Error {
                        code: failure.kind().to_owned(),
                        message: failure.message(),
                    },
                )
            }
        };
        let mut running = self.running.lock().await;
        running.remove(&chat);
        let applied = self.apply(chat, turn_event).await;
        drop(running);
        if applied.is_err() {
            log_end_refused(turn_event);
        }
        // The last event goes out after the state change, so the chat accepts the next turn
        // when the client reads it. A closed stream means the client left.
        let _closed = events.send(last_event).await;
    }

    async fn record_failure(&self, chat: Uuid, failure: AskFailure) {
        log_turn_failed(failure);
        let body = json!({ "kind": failure.kind() });
        if let Err(error) = self
            .chats
            .append_chat_step(chat, ChatStepKind::Failure, &body)
            .await
        {
            let _refusal = store_refusal(error);
        }
    }

    async fn apply(&self, chat: Uuid, event: ChatTurnEvent) -> Result<ChatTurn, TurnRefusal> {
        match self.chats.apply_chat_turn_event(chat, event).await {
            Ok(ChatTurnChange::Changed(turn)) => {
                log_transition(turn);
                Ok(turn)
            }
            Ok(ChatTurnChange::Refused(refusal)) => Err(TurnRefusal::WrongState(refusal.current)),
            Ok(ChatTurnChange::NoChat) => Err(TurnRefusal::NoChat),
            Err(error) => Err(store_refusal(error)),
        }
    }
}

/// Logs the store failure's kind. The store's own text never leaves this function.
fn store_refusal(error: lifefs_store::Error) -> TurnRefusal {
    let kind = crate::store_port::StoreError::from(error).kind();
    tracing::warn!(error.kind = kind, "chat store call failed");
    TurnRefusal::Store
}

fn log_transition(turn: ChatTurn) {
    let to: &'static str = turn.into();
    tracing::info!(
        lifecycle.name = "chat_turn",
        lifecycle.to = to,
        "chat turn changed"
    );
}

fn log_turn_failed(failure: AskFailure) {
    tracing::warn!(error.kind = failure.kind(), "chat turn failed");
}

fn log_end_refused(event: ChatTurnEvent) {
    let event: &'static str = event.into();
    tracing::error!(
        lifecycle.name = "chat_turn",
        error.kind = event,
        "chat turn end was refused"
    );
}
