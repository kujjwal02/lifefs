//! What a turn sends over SSE, and why a turn fails.

use lifefs_agents::Failure;
use serde::Serialize;
use utoipa::ToSchema;

use super::citations::Citation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Succeeded,
    Failed,
}

/// Why a turn failed. The wording holds no chat content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskFailure {
    Agent(Failure),
    Store,
    /// The model kept calling tools and never answered.
    TooManyMoves,
}

impl AskFailure {
    /// The `error.kind` log value and the SSE error code.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Agent(failure) => failure.code(),
            Self::Store => "store_internal",
            Self::TooManyMoves => "too_many_moves",
        }
    }

    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::Agent(failure) => failure.to_string(),
            Self::Store => "The store failed. The server log has the kind.".to_owned(),
            Self::TooManyMoves => "The agent did not reach an answer. Ask again.".to_owned(),
        }
    }
}

/// One SSE event of a turn. The SSE event name is [`AskEvent::name`]; the data is this as JSON.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AskEvent {
    /// The next part of the answer. Its citations are already checked.
    Delta {
        text: String,
    },
    ToolStart {
        tool: String,
    },
    ToolEnd {
        tool: String,
        outcome: ToolOutcome,
    },
    /// The answer is complete. `dropped_citation_count` marks were removed because no stored
    /// transcript line matches them.
    MessageEnd {
        citations: Vec<Citation>,
        dropped_citation_count: u32,
    },
    /// The turn ended without an answer. `code` is `cancelled` after a stop request.
    Error {
        code: String,
        message: String,
    },
}

impl AskEvent {
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Delta { .. } => "delta",
            Self::ToolStart { .. } => "tool_start",
            Self::ToolEnd { .. } => "tool_end",
            Self::MessageEnd { .. } => "message_end",
            Self::Error { .. } => "error",
        }
    }
}
