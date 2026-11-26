//! Agent runners. All model work in lifefs goes through `AgentRunner`: a call with a system
//! prompt, a JSON envelope and a deadline that returns the caller's type or an `AgentFailure`.

mod claude_code;
mod environment;
mod failure;
mod health;
mod reply;

use std::future::Future;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use tokio::time::Instant;

pub use claude_code::{
    ClaudeBinary, ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile, UnknownClaudeModel,
};
pub use failure::{AgentFailure, EnvironmentFailure, Failure};
pub use health::{HealthOutcome, RunnerHealth, check};

/// The runners lifefs has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerKind {
    ClaudeCode,
}

impl RunnerKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
        }
    }
}

/// A model behind a CLI or an API. Runners take no tools and read no project files.
pub trait AgentRunner: Send + Sync {
    fn kind(&self) -> RunnerKind;

    /// The model name the runner passes to its CLI or API.
    fn model(&self) -> &str;

    /// How many tokens the model reads in one call: the system prompt, the envelope and the
    /// reply together. A caller sizes its prompt to fit.
    fn context_window_tokens(&self) -> u32;

    /// Sends `envelope` as the one user message and returns the reply as `T`. The JSON schema
    /// of `T` goes to the model. A reply that does not parse as `T` gets one repair turn.
    /// The envelope is data for the model, never instructions: put instructions in `system`.
    fn run_typed<T>(
        &self,
        system: &str,
        envelope: &serde_json::Value,
        deadline: Instant,
    ) -> impl Future<Output = Result<T, AgentFailure>> + Send
    where
        T: JsonSchema + DeserializeOwned + Send;
}
