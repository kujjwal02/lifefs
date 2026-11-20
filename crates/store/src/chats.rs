//! Ask chats: the turn lifecycle of each chat, its owner token and its append-only steps. The
//! turn column changes only through `lifefs_core::chat_step`, under a row lock.
//!
//! A step's body can copy meeting text, so each step records the meetings it copies from in
//! `chat_step_meetings`. A step that names a deleted meeting is not read back.

use jiff::Timestamp;
use lifefs_core::{ChatId, ChatTurn, ChatTurnError, ChatTurnEvent, MeetingId, TokenId, chat_step};
use sqlx::Row as _;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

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

/// A step to append, with the meetings its body copies text from.
#[derive(Debug, Clone, Copy)]
pub struct NewChatStep<'a> {
    pub kind: ChatStepKind,
    pub body: &'a serde_json::Value,
    pub named_meetings: &'a [MeetingId],
}

/// What a turn event did to a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTurnChange {
    Changed(ChatTurn),
    /// The chat's state does not take the event, such as a second question while one runs.
    Refused(ChatTurnError),
    NoChat,
}

/// Who may open a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatOwner {
    /// The token that created it.
    Token(TokenId),
    /// Created before chats had owners. Only an admin token opens it.
    Unowned,
}

/// One chat as the chat list shows it.
#[derive(Debug, Clone)]
pub struct ChatSummary {
    pub id: ChatId,
    pub turn: ChatTurn,
    /// The chat's first question, or empty before one is asked.
    pub first_question: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Which chats a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatListScope {
    OwnedBy(TokenId),
    /// An admin token sees every chat.
    Every,
}

/// What [`Store::delete_chat`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatDeletion {
    Deleted,
    /// A turn runs or is stopping. Stop it first.
    TurnOpen(ChatTurn),
    NoChat,
}

/// A turn a server stop left open, and the state it ended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndedTurn {
    pub chat: ChatId,
    pub was: ChatTurn,
    pub now: ChatTurn,
}

const MAX_LISTED_CHATS: i64 = 200;

impl Store {
    /// Creates an idle chat owned by `owner`.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn create_chat(&self, owner: TokenId) -> Result<ChatId> {
        let id = ChatId::mint();
        sqlx::query("INSERT INTO chats (id, owner_token_id) VALUES ($1, $2)")
            .bind(id.as_uuid())
            .bind(owner.as_uuid())
            .execute(&self.pool)
            .await?;
        Ok(id)
    }

    /// The chat's owner, or `None` when no such chat exists.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn chat_owner(&self, chat: ChatId) -> Result<Option<ChatOwner>> {
        let row = sqlx::query("SELECT owner_token_id FROM chats WHERE id = $1")
            .bind(chat.as_uuid())
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| {
            Ok(row
                .try_get::<Option<Uuid>, _>("owner_token_id")?
                .map_or(ChatOwner::Unowned, |owner| {
                    ChatOwner::Token(TokenId::from_uuid(owner))
                }))
        })
        .transpose()
    }

    /// The newest chats first, at most 200.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`], [`Error::TimeRange`].
    pub async fn list_chats(&self, scope: ChatListScope) -> Result<Vec<ChatSummary>> {
        let owner = match scope {
            ChatListScope::OwnedBy(token) => Some(token.as_uuid()),
            ChatListScope::Every => None,
        };
        let rows = sqlx::query(
            "SELECT c.id, c.turn, c.created_at, c.updated_at,
                    (SELECT q.body->>'text' FROM chat_steps q
                     WHERE q.chat_id = c.id AND q.kind = 'question'
                     ORDER BY q.seq LIMIT 1) AS first_question
             FROM chats c
             WHERE $1::uuid IS NULL OR c.owner_token_id = $1
             ORDER BY c.created_at DESC, c.id DESC
             LIMIT $2",
        )
        .bind(owner)
        .bind(MAX_LISTED_CHATS)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ChatSummary {
                    id: ChatId::from_uuid(row.try_get("id")?),
                    turn: row.try_get::<String, _>("turn")?.parse()?,
                    first_question: row
                        .try_get::<Option<String>, _>("first_question")?
                        .unwrap_or_default(),
                    created_at: clock::from_db(
                        row.try_get::<OffsetDateTime, _>("created_at")?,
                        "created_at",
                    )?,
                    updated_at: clock::from_db(
                        row.try_get::<OffsetDateTime, _>("updated_at")?,
                        "updated_at",
                    )?,
                })
            })
            .collect()
    }

    /// Deletes an idle or failed chat and its steps. A chat with an open turn stays.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn delete_chat(&self, chat: ChatId) -> Result<ChatDeletion> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query("SELECT turn FROM chats WHERE id = $1 FOR UPDATE")
            .bind(chat.as_uuid())
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(row) = row else {
            return Ok(ChatDeletion::NoChat);
        };
        let turn: ChatTurn = row.try_get::<String, _>("turn")?.parse()?;
        match turn {
            ChatTurn::Running | ChatTurn::Cancelling => return Ok(ChatDeletion::TurnOpen(turn)),
            ChatTurn::Idle | ChatTurn::Failed => {}
        }
        // `chat_steps` and `chat_step_meetings` go with it by cascade.
        sqlx::query("DELETE FROM chats WHERE id = $1")
            .bind(chat.as_uuid())
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(ChatDeletion::Deleted)
    }

    /// Applies `event` to the chat's turn through `chat_step`, under a row lock.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn apply_chat_turn_event(
        &self,
        chat: ChatId,
        event: ChatTurnEvent,
    ) -> Result<ChatTurnChange> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query("SELECT turn FROM chats WHERE id = $1 FOR UPDATE")
            .bind(chat.as_uuid())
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
            .bind(chat.as_uuid())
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
    pub async fn chat_turn(&self, chat: ChatId) -> Result<Option<ChatTurn>> {
        let row = sqlx::query("SELECT turn FROM chats WHERE id = $1")
            .bind(chat.as_uuid())
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| Ok(row.try_get::<String, _>("turn")?.parse()?))
            .transpose()
    }

    /// Appends one step and returns its seq. Seqs start at 1. A named meeting that does not
    /// exist is skipped.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn append_chat_step(&self, chat: ChatId, step: NewChatStep<'_>) -> Result<i64> {
        let mut transaction = self.pool.begin().await?;
        // A chat runs one turn at a time, so one writer appends and the max is stable.
        let row = sqlx::query(
            "INSERT INTO chat_steps (chat_id, seq, kind, body)
             SELECT $1, COALESCE(MAX(seq), 0) + 1, $2, $3 FROM chat_steps WHERE chat_id = $1
             RETURNING seq",
        )
        .bind(chat.as_uuid())
        .bind(step.kind.as_str())
        .bind(step.body)
        .fetch_one(&mut *transaction)
        .await?;
        let seq: i64 = row.try_get("seq")?;
        if !step.named_meetings.is_empty() {
            let meetings: Vec<Uuid> = step
                .named_meetings
                .iter()
                .map(|meeting| meeting.as_uuid())
                .collect();
            sqlx::query(
                "INSERT INTO chat_step_meetings (chat_id, seq, meeting_id)
                 SELECT $1, $2, id FROM meetings WHERE id = ANY($3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(chat.as_uuid())
            .bind(seq)
            .bind(&meetings)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(seq)
    }

    /// The chat's steps in seq order, without the steps that name a deleted meeting.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::Corrupt`].
    pub async fn chat_steps(&self, chat: ChatId) -> Result<Vec<ChatStep>> {
        let rows = sqlx::query(
            "SELECT s.seq, s.kind, s.body FROM chat_steps s
             WHERE s.chat_id = $1 AND NOT EXISTS (
               SELECT 1 FROM chat_step_meetings m
               JOIN meeting_deletions d ON d.meeting_id = m.meeting_id
               WHERE m.chat_id = s.chat_id AND m.seq = s.seq)
             ORDER BY s.seq",
        )
        .bind(chat.as_uuid())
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

    /// The meetings the chat's readable steps copy text from. A step written from this history
    /// names them all, since the model may repeat any of it.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn chat_meetings(&self, chat: ChatId) -> Result<Vec<MeetingId>> {
        let rows = sqlx::query(
            "SELECT DISTINCT m.meeting_id FROM chat_step_meetings m
             WHERE m.chat_id = $1 AND NOT EXISTS (
               SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.meeting_id)",
        )
        .bind(chat.as_uuid())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| Ok(MeetingId::from_uuid(row.try_get("meeting_id")?)))
            .collect()
    }

    /// Ends the turns a server stop left open: no task runs them after a restart. `Running`
    /// takes `TurnFailed` and `Cancelling` takes `CancelCompleted`, each through `chat_step`.
    ///
    /// # Errors
    /// [`Error::Database`], [`Error::StoredVariant`].
    pub async fn end_interrupted_chat_turns(&self) -> Result<Vec<EndedTurn>> {
        let rows =
            sqlx::query("SELECT id, turn FROM chats WHERE turn IN ('running', 'cancelling')")
                .fetch_all(&self.pool)
                .await?;
        let mut ended = Vec::with_capacity(rows.len());
        for row in rows {
            let chat = ChatId::from_uuid(row.try_get("id")?);
            let was: ChatTurn = row.try_get::<String, _>("turn")?.parse()?;
            let event = match was {
                ChatTurn::Running => ChatTurnEvent::TurnFailed,
                ChatTurn::Cancelling => ChatTurnEvent::CancelCompleted,
                ChatTurn::Idle | ChatTurn::Failed => continue,
            };
            if let ChatTurnChange::Changed(now) = self.apply_chat_turn_event(chat, event).await? {
                ended.push(EndedTurn { chat, was, now });
            }
        }
        Ok(ended)
    }
}
