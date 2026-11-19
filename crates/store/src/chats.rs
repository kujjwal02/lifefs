//! Ask chats: the turn lifecycle of each chat and its append-only steps. The turn column changes
//! only through `lifefs_core::chat_step`, under a row lock.

use lifefs_core::{ChatTurn, ChatTurnError, ChatTurnEvent, chat_step};
use sqlx::Row as _;
use uuid::Uuid;

use crate::{Error, Result, Store};

/// What one row of a chat's history is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatStepKind {
    Question,
    ToolCall,
    ToolResult,
    Answer,
    Failure,
}

impl ChatStepKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::Answer => "answer",
            Self::Failure => "failure",
        }
    }

    fn from_stored(text: &str) -> Result<Self> {
        [
            Self::Question,
            Self::ToolCall,
            Self::ToolResult,
            Self::Answer,
            Self::Failure,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
        .ok_or(Error::Corrupt {
            field: "chat_steps.kind",
        })
    }
}

#[derive(Debug, Clone)]
pub struct ChatStep {
    pub seq: i64,
    pub kind: ChatStepKind,
    pub body: serde_json::Value,
}

/// What a turn event did to a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTurnChange {
    Changed(ChatTurn),
    /// The chat's state does not take the event, such as a second question while one runs.
    Refused(ChatTurnError),
    NoChat,
}

impl Store {
    /// Creates an idle chat.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn create_chat(&self) -> Result<Uuid> {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO chats (id) VALUES ($1)")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(id)
    }

    /// Applies `event` to the chat's turn through `chat_step`, under a row lock.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn apply_chat_turn_event(
        &self,
        chat: Uuid,
        event: ChatTurnEvent,
    ) -> Result<ChatTurnChange> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query("SELECT turn FROM chats WHERE id = $1 FOR UPDATE")
            .bind(chat)
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(row) = row else {
            return Ok(ChatTurnChange::NoChat);
        };
        let current: ChatTurn = row.try_get::<String, _>("turn")?.parse()?;
        let next = match chat_step(&current, &event) {
            Ok(next) => next,
            Err(refusal) => return Ok(ChatTurnChange::Refused(refusal)),
        };
        sqlx::query("UPDATE chats SET turn = $2, updated_at = now() WHERE id = $1")
            .bind(chat)
            .bind(next.to_string())
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(ChatTurnChange::Changed(next))
    }

    /// The chat's turn state, or `None` when no such chat exists.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn chat_turn(&self, chat: Uuid) -> Result<Option<ChatTurn>> {
        let row = sqlx::query("SELECT turn FROM chats WHERE id = $1")
            .bind(chat)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| Ok(row.try_get::<String, _>("turn")?.parse()?))
            .transpose()
    }

    /// Appends one step and returns its seq. Seqs start at 1 and have no gaps.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn append_chat_step(
        &self,
        chat: Uuid,
        kind: ChatStepKind,
        body: &serde_json::Value,
    ) -> Result<i64> {
        // A chat runs one turn at a time, so one writer appends and the max is stable.
        let row = sqlx::query(
            "INSERT INTO chat_steps (chat_id, seq, kind, body)
             SELECT $1, COALESCE(MAX(seq), 0) + 1, $2, $3 FROM chat_steps WHERE chat_id = $1
             RETURNING seq",
        )
        .bind(chat)
        .bind(kind.as_str())
        .bind(body)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.try_get("seq")?)
    }

    /// Every step of the chat in seq order.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::Corrupt`].
    pub async fn chat_steps(&self, chat: Uuid) -> Result<Vec<ChatStep>> {
        let rows =
            sqlx::query("SELECT seq, kind, body FROM chat_steps WHERE chat_id = $1 ORDER BY seq")
                .bind(chat)
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ChatStep {
                    seq: row.try_get("seq")?,
                    kind: ChatStepKind::from_stored(row.try_get::<&str, _>("kind")?)?,
                    body: row.try_get("body")?,
                })
            })
            .collect()
    }

    /// Ends the turns a server stop left open: no task runs them after a restart. `Running`
    /// takes `TurnFailed` and `Cancelling` takes `CancelCompleted`, each through `chat_step`.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn end_interrupted_chat_turns(&self) -> Result<u64> {
        let rows =
            sqlx::query("SELECT id, turn FROM chats WHERE turn IN ('running', 'cancelling')")
                .fetch_all(&self.pool)
                .await?;
        let mut ended_count = 0_u64;
        for row in rows {
            let chat: Uuid = row.try_get("id")?;
            let turn: ChatTurn = row.try_get::<String, _>("turn")?.parse()?;
            let event = match turn {
                ChatTurn::Running => ChatTurnEvent::TurnFailed,
                ChatTurn::Cancelling => ChatTurnEvent::CancelCompleted,
                ChatTurn::Idle | ChatTurn::Failed => continue,
            };
            if let ChatTurnChange::Changed(_) = self.apply_chat_turn_event(chat, event).await? {
                ended_count = ended_count.saturating_add(1);
            }
        }
        Ok(ended_count)
    }
}
