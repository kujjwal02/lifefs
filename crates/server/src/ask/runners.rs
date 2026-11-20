//! The runner each Ask turn uses: the one `llm.provider` and `llm.model` name at turn start, so
//! a settings change applies to the next question without a restart.

use std::sync::Arc;

use lifefs_agents::{ClaudeCode, ClaudeModel};
use lifefs_settings::{LlmProvider, Settings};

use super::event::AskFailure;

/// One runner per Claude model, made once in `serve.rs`. Each keeps its captured login shell
/// environment between turns.
pub struct AskRunners {
    opus: Arc<ClaudeCode>,
    sonnet: Arc<ClaudeCode>,
    haiku: Arc<ClaudeCode>,
}

impl AskRunners {
    #[must_use]
    pub fn new() -> Self {
        Self {
            opus: Arc::new(ClaudeCode::new(ClaudeModel::Opus)),
            sonnet: Arc::new(ClaudeCode::new(ClaudeModel::Sonnet)),
            haiku: Arc::new(ClaudeCode::new(ClaudeModel::Haiku)),
        }
    }

    /// The runner the settings name.
    ///
    /// # Errors
    /// [`AskFailure::NoRunner`] when no provider is set, or one with no runner yet, or
    /// `llm.model` is not a Claude model.
    pub fn for_settings(&self, settings: &Settings) -> Result<Arc<ClaudeCode>, AskFailure> {
        match settings.llm.provider {
            Some(LlmProvider::ClaudeCode) => {}
            None | Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => {
                return Err(AskFailure::NoRunner);
            }
        }
        let model = match settings.llm.model.as_deref() {
            None => ClaudeModel::default(),
            Some(name) => name.parse().map_err(|_unknown| AskFailure::NoRunner)?,
        };
        Ok(Arc::clone(match model {
            ClaudeModel::Opus => &self.opus,
            ClaudeModel::Sonnet => &self.sonnet,
            ClaudeModel::Haiku => &self.haiku,
        }))
    }
}

impl Default for AskRunners {
    fn default() -> Self {
        Self::new()
    }
}
