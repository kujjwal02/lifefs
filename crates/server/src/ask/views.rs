//! What the chat routes send: the chat list and one chat's history, read from stored steps.

use jiff::Timestamp;
use lifefs_core::{ChatId, ChatTurn};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::chat_port::{ChatStep, ChatStepKind, ChatSummary};
use super::citations::Citation;
use super::event::ToolOutcome;

/// The first question is cut to this many characters in the chat list.
const MAX_TITLE_CHARS: usize = 120;

#[derive(Debug, Serialize, ToSchema)]
pub struct ChatSummaryView {
    #[schema(value_type = String, format = Uuid)]
    pub id: ChatId,
    /// `idle`, `running`, `cancelling` or `failed`.
    #[schema(value_type = String)]
    pub turn: ChatTurn,
    /// The chat's first question, up to 120 characters. Empty before the first question.
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<ChatSummary> for ChatSummaryView {
    fn from(chat: ChatSummary) -> Self {
        Self {
            id: chat.id,
            turn: chat.turn,
            title: chat.first_question.chars().take(MAX_TITLE_CHARS).collect(),
            created_at: chat.created_at,
            updated_at: chat.updated_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ChatHistoryView {
    #[schema(value_type = String, format = Uuid)]
    pub id: ChatId,
    #[schema(value_type = String)]
    pub turn: ChatTurn,
    /// In order. A step that copied text from a deleted meeting is left out.
    pub steps: Vec<ChatStepView>,
}

/// One stored step. Tool steps carry the tool name and outcome only, not the data they read.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatStepView {
    Question {
        seq: i64,
        text: String,
    },
    ToolCall {
        seq: i64,
        tool: String,
    },
    ToolResult {
        seq: i64,
        tool: String,
        outcome: ToolOutcome,
        /// The result was cut to the stored size cap.
        truncated: bool,
    },
    Answer {
        seq: i64,
        text: String,
        citations: Vec<Citation>,
    },
    Failure {
        seq: i64,
        /// The `AskEvent::Error` code the turn ended with.
        code: String,
    },
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
}

#[derive(Deserialize)]
struct ToolBody {
    tool: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Deserialize)]
struct AnswerBody {
    text: String,
    citations: Vec<Citation>,
}

#[derive(Deserialize)]
struct FailureBody {
    kind: String,
}

/// A stored step body that does not have its kind's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorruptStep;

impl TryFrom<&ChatStep> for ChatStepView {
    type Error = CorruptStep;

    fn try_from(step: &ChatStep) -> Result<Self, CorruptStep> {
        let seq = step.seq;
        let body = &step.body;
        let parsed = match step.kind {
            ChatStepKind::Question => {
                TextBody::deserialize(body).map(|TextBody { text }| Self::Question { seq, text })
            }
            ChatStepKind::ToolCall => ToolBody::deserialize(body).map(|tool| Self::ToolCall {
                seq,
                tool: tool.tool,
            }),
            ChatStepKind::ToolResult => ToolBody::deserialize(body).map(|tool| Self::ToolResult {
                seq,
                outcome: match tool.error {
                    Some(_) => ToolOutcome::Failed,
                    None => ToolOutcome::Succeeded,
                },
                tool: tool.tool,
                truncated: tool.truncated,
            }),
            ChatStepKind::Answer => AnswerBody::deserialize(body).map(|answer| Self::Answer {
                seq,
                text: answer.text,
                citations: answer.citations,
            }),
            ChatStepKind::Failure => FailureBody::deserialize(body)
                .map(|FailureBody { kind }| Self::Failure { seq, code: kind }),
        };
        parsed.map_err(|_unparsed| CorruptStep)
    }
}
