//! Ask: chat turns over meetings. A chat runs one turn at a time (`lifefs_core::ChatTurn`), and
//! the token that created a chat owns it.
//!
//! Each turn runs in its own task, from its first state change to its last, so a client that
//! leaves never strands a chat in `Running`. The `running` map lists the chats that a task
//! changes: a live turn, or a stop repairing a turn no task runs. Its lock is held only to read
//! or change the map, never across a store call.

mod answer;
mod budget;
pub mod chat_port;
mod citations;
pub mod event;
mod lifecycle;
mod postgres_chats;
pub mod runners;
mod turn;
pub mod views;

use std::collections::HashMap;
use std::sync::Arc;

use lifefs_core::{ChatId, ChatTurn, ChatTurnEvent};
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use self::chat_port::{ChatDeletion, ChatListScope, ChatOwner, ChatStep, ChatStore, ChatSummary};
use self::event::AskEvent;
use self::runners::AskRunners;
use crate::app::AppState;
use crate::guard::Caller;
use crate::store_port::StoreError;

/// Events buffered for a slow client before the turn waits for it.
const EVENT_BUFFER_LEN: usize = 64;

/// Turns that run at once, across every chat. A turn makes up to 8 model calls of 2 minutes
/// each, and every call spends the owner's model budget.
const MAX_RUNNING_TURNS: usize = 2;

/// Why a chat request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnRefusal {
    /// No chat has this id, or the caller does not own it.
    NoChat,
    /// The chat's state does not take the request: a turn already runs, or none runs to stop.
    WrongState(ChatTurn),
    /// [`MAX_RUNNING_TURNS`] turns already run.
    Busy,
    Store,
}

/// Who changes a chat's turn now. A chat with no entry is changed by no task.
enum ChatTask {
    /// A turn's task runs; the token stops it.
    Turn(CancellationToken),
    /// A stop request is ending a turn the store shows open with no task.
    Repair,
}

pub struct AskService {
    chats: Arc<dyn ChatStore>,
    settings: Arc<SettingsService<Store>>,
    runners: AskRunners,
    running: Mutex<HashMap<ChatId, ChatTask>>,
    turn_slots: Arc<Semaphore>,
}

impl AskService {
    #[must_use]
    pub fn new(
        chats: Arc<dyn ChatStore>,
        settings: Arc<SettingsService<Store>>,
        runners: AskRunners,
    ) -> Self {
        Self {
            chats,
            settings,
            runners,
            running: Mutex::new(HashMap::new()),
            turn_slots: Arc::new(Semaphore::new(MAX_RUNNING_TURNS)),
        }
    }

    /// Ends the turns a server stop left open and records a `failure` step for each turn that
    /// was running. `serve.rs` calls it once, before the router serves.
    ///
    /// # Errors
    /// [`StoreError`] when the store fails.
    pub async fn recover_interrupted(&self) -> Result<(), StoreError> {
        let ended = self.chats.end_interrupted_turns().await?;
        for turn in &ended {
            lifecycle::log_transition(turn.chat, turn.now);
            match turn.was {
                ChatTurn::Running => {
                    lifecycle::record_failure(
                        self.chats.as_ref(),
                        turn.chat,
                        event::AskFailure::ServerRestart,
                    )
                    .await;
                }
                // The owner asked to stop: the turn ends `Idle`, as `chat_step` decides for a
                // turn that fails while it is cancelling.
                ChatTurn::Cancelling | ChatTurn::Idle | ChatTurn::Failed => {}
            }
        }
        lifecycle::log_recovered(ended.len());
        Ok(())
    }

    /// Creates an idle chat that the caller's token owns.
    ///
    /// # Errors
    /// [`TurnRefusal::Store`].
    pub async fn create_chat(&self, caller: &Caller) -> Result<ChatId, TurnRefusal> {
        self.chats
            .create_chat(caller.token)
            .await
            .map_err(store_refusal)
    }

    /// The caller's chats, newest first. An admin token sees every chat.
    ///
    /// # Errors
    /// [`TurnRefusal::Store`].
    pub async fn list_chats(&self, caller: &Caller) -> Result<Vec<ChatSummary>, TurnRefusal> {
        let scope = if caller.is_admin() {
            ChatListScope::Every
        } else {
            ChatListScope::OwnedBy(caller.token)
        };
        self.chats.list_chats(scope).await.map_err(store_refusal)
    }

    /// The chat's turn state and its steps.
    ///
    /// # Errors
    /// [`TurnRefusal::NoChat`] or [`TurnRefusal::Store`].
    pub async fn history(
        &self,
        caller: &Caller,
        chat: ChatId,
    ) -> Result<(ChatTurn, Vec<ChatStep>), TurnRefusal> {
        self.authorize(caller, chat).await?;
        let turn = self
            .chats
            .turn(chat)
            .await
            .map_err(store_refusal)?
            .ok_or(TurnRefusal::NoChat)?;
        let steps = self.chats.steps(chat).await.map_err(store_refusal)?;
        Ok((turn, steps))
    }

    /// Deletes a chat with no open turn, and its steps.
    ///
    /// # Errors
    /// [`TurnRefusal`] when the chat is unknown, has a turn open, or the store fails.
    pub async fn delete_chat(&self, caller: &Caller, chat: ChatId) -> Result<(), TurnRefusal> {
        self.authorize(caller, chat).await?;
        if self.running.lock().await.contains_key(&chat) {
            return Err(TurnRefusal::WrongState(ChatTurn::Running));
        }
        match self.chats.delete_chat(chat).await.map_err(store_refusal)? {
            ChatDeletion::Deleted => Ok(()),
            ChatDeletion::TurnOpen(turn) => Err(TurnRefusal::WrongState(turn)),
            ChatDeletion::NoChat => Err(TurnRefusal::NoChat),
        }
    }

    /// Starts a turn in its own task and returns its events. The turn stops when the receiver
    /// is dropped.
    ///
    /// # Errors
    /// [`TurnRefusal`] when the chat is unknown, already runs a turn, too many turns run, or
    /// the store fails.
    pub async fn start_turn(
        self: &Arc<Self>,
        app: AppState,
        caller: &Caller,
        chat: ChatId,
        question: String,
    ) -> Result<mpsc::Receiver<AskEvent>, TurnRefusal> {
        self.authorize(caller, chat).await?;
        let cancelled = CancellationToken::new();
        let slot = {
            let mut running = self.running.lock().await;
            if running.contains_key(&chat) {
                return Err(TurnRefusal::WrongState(ChatTurn::Running));
            }
            // After the state check, so a second question to a running chat gets 409, not 429.
            let slot = Arc::clone(&self.turn_slots)
                .try_acquire_owned()
                .map_err(|_none_free| TurnRefusal::Busy)?;
            running.insert(chat, ChatTask::Turn(cancelled.clone()));
            slot
        };
        let (events, receiver) = mpsc::channel(EVENT_BUFFER_LEN);
        // The request's span, so the turn's lines keep its trace id.
        tokio::spawn(
            lifecycle::supervise(lifecycle::TurnStart {
                service: Arc::clone(self),
                app,
                chat,
                question,
                events,
                cancelled,
                slot,
            })
            .in_current_span(),
        );
        Ok(receiver)
    }

    /// Asks the chat's running turn to stop. A chat the store shows open with no live task is
    /// stepped to `Idle` here, since no task is left to complete the cancel.
    ///
    /// # Errors
    /// [`TurnRefusal`] when the chat is unknown or the store fails. A chat that runs no turn
    /// comes back unchanged.
    pub async fn stop_turn(
        self: &Arc<Self>,
        caller: &Caller,
        chat: ChatId,
    ) -> Result<ChatTurn, TurnRefusal> {
        self.authorize(caller, chat).await?;
        {
            let mut running = self.running.lock().await;
            match running.get(&chat) {
                Some(ChatTask::Turn(cancelled)) => {
                    // The turn's task steps the store through `Cancelling` when it sees the
                    // signal.
                    cancelled.cancel();
                    return Ok(ChatTurn::Cancelling);
                }
                Some(ChatTask::Repair) => return Ok(ChatTurn::Cancelling),
                None => {
                    // Reserved, so no turn starts while the store is stepped below.
                    running.insert(chat, ChatTask::Repair);
                }
            }
        }
        // Its own task, so a client that leaves mid-repair cannot drop it before the
        // reservation is freed.
        let service = Arc::clone(self);
        tokio::spawn(
            async move {
                let chats = service.chats.as_ref();
                // A cancel leaves an idle or failed chat as it is, so Stop returns it unchanged.
                // Only a cancelling chat has no task left to complete the cancel.
                let repaired = match lifecycle::apply(chats, chat, ChatTurnEvent::CancelRequested)
                    .await
                {
                    Ok(ChatTurn::Cancelling) => {
                        lifecycle::apply(chats, chat, ChatTurnEvent::CancelCompleted).await
                    }
                    Ok(turn @ (ChatTurn::Idle | ChatTurn::Failed | ChatTurn::Running)) => Ok(turn),
                    Err(refusal) => Err(refusal),
                };
                service.running.lock().await.remove(&chat);
                repaired
            }
            .in_current_span(),
        )
        .await
        .unwrap_or_else(|_panicked| {
            tracing::error!(
                error.kind = "chat_repair_panicked",
                "chat stop repair panicked"
            );
            Err(TurnRefusal::Store)
        })
    }

    /// Refuses a chat the caller's token does not own as if it did not exist. An admin token
    /// opens every chat.
    async fn authorize(&self, caller: &Caller, chat: ChatId) -> Result<(), TurnRefusal> {
        let owner = self
            .chats
            .chat_owner(chat)
            .await
            .map_err(store_refusal)?
            .ok_or(TurnRefusal::NoChat)?;
        let is_owner = match owner {
            ChatOwner::Token(token) => token == caller.token,
            ChatOwner::Unowned => false,
        };
        if is_owner || caller.is_admin() {
            Ok(())
        } else {
            Err(TurnRefusal::NoChat)
        }
    }
}

/// Logs the store failure's kind. The store's own text never leaves this function.
fn store_refusal(error: StoreError) -> TurnRefusal {
    tracing::warn!(error.kind = error.kind(), "chat store call failed");
    TurnRefusal::Store
}
