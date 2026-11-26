//! What a turn sends over SSE, and why a turn fails.

use lifefs_agents::Failure;
use lifefs_settings::LlmProvider;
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
    /// `llm.provider` is not set.
    NoProvider,
    /// `llm.provider` names a provider with no runner.
    ProviderHasNoRunner(LlmProvider),
    /// `llm.model` is not a Claude Code model alias.
    UnknownModel,
    /// The settings could not be read.
    Settings,
    /// The turn's task panicked.
    Panicked,
    /// The server stopped while the turn ran.
    ServerRestart,
    /// The chat was deleted or changed state while the turn started.
    ChatChanged,
}

impl AskFailure {
    /// The `error.kind` log value and the SSE error code.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Agent(failure) => failure.code(),
            Self::Store => "store_internal",
            Self::TooManyMoves => "too_many_moves",
            Self::NoProvider | Self::ProviderHasNoRunner(_) | Self::UnknownModel => "no_runner",
            Self::Settings => "settings_unreadable",
            Self::Panicked => "turn_panicked",
            Self::ServerRestart => "server_restart",
            Self::ChatChanged => "chat_changed",
        }
    }

    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::Agent(failure) => failure.to_string(),
            Self::Store => "The store failed. The server log has the kind.".to_owned(),
            Self::TooManyMoves => "The agent did not reach an answer. Ask again.".to_owned(),
            Self::NoProvider => {
                "Notes use Claude Code only. Choose Claude Code in Settings, Notes.".to_owned()
            }
            Self::ProviderHasNoRunner(provider) => format!(
                "llm.provider {} has no runner; it must be claude-code. Choose Claude Code in Settings, Notes.",
                provider.as_str()
            ),
            Self::UnknownModel => {
                "llm.model must be opus, sonnet or haiku for Claude Code.".to_owned()
            }
            Self::Settings => {
                "The settings could not be read. The server log has the kind.".to_owned()
            }
            Self::Panicked => {
                "The turn failed in the server. The server log has the kind.".to_owned()
            }
            Self::ServerRestart => "The server stopped while the turn ran. Ask again.".to_owned(),
            Self::ChatChanged => "The chat changed while the turn started. Ask again.".to_owned(),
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
    /// `tool` is a tool name from `tools/list`, or `unknown` for a name the model made up.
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

/// The data of the `error` event sent when an event does not serialize, which only a code bug
/// causes. A constant, so the failure arm cannot fail too.
pub const UNSERIALIZABLE_EVENT_JSON: &str = r#"{"type":"error","code":"internal","message":"The server could not encode an event. The server log has the kind."}"#;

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
