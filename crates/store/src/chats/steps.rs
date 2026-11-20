//! The steps of a chat: append, read back without deleted meetings, and the purge erase.

use lifefs_core::{ChatId, MeetingId};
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

/// A step to append, with the meetings its body copies text from.
#[derive(Debug, Clone, Copy)]
pub struct NewChatStep<'a> {
    pub kind: ChatStepKind,
    pub body: &'a serde_json::Value,
    pub named_meetings: &'a [MeetingId],
}

impl Store {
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

    /// Erases every chat step that names `meeting`, for the meeting purge (decision 65). These
    /// are the steps [`Store::chat_steps`] already hides. Returns how many steps went. Running it
    /// again erases nothing more. It erases only once the purge has erased the meeting's content:
    /// before that, an undo can still restore the meeting, and its steps with it.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn erase_meeting_chat_steps(&self, meeting: MeetingId) -> Result<u64> {
        // `chat_step_meetings` rows of the erased steps go with them by cascade.
        let erased = sqlx::query(
            "DELETE FROM chat_steps s USING chat_step_meetings m
             WHERE m.chat_id = s.chat_id AND m.seq = s.seq AND m.meeting_id = $1
               AND EXISTS (
                 SELECT 1 FROM meeting_deletions d
                 WHERE d.meeting_id = $1 AND d.state IN ('content_erased', 'purged'))",
        )
        .bind(meeting.as_uuid())
        .execute(&self.pool)
        .await?;
        Ok(erased.rows_affected())
    }
}
