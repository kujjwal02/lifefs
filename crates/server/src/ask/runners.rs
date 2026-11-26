//! The runner each Ask turn uses: the one `llm.provider`, `llm.model`, `llm.effort` and
//! `llm.claude_config_dir` name at turn start, so a settings change applies to the next question
//! without a restart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_agents::{ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile};
use lifefs_settings::{LlmProvider, Settings};

use super::event::AskFailure;

/// One runner per Claude model and effort of the current profile, made on first use. Each keeps
/// its captured login shell environment between turns, so a runner is reused rather than made per
/// turn. A profile change drops the old profile's runners, so the map holds at most one per model
/// and effort.
pub struct AskRunners {
    by_choice: Mutex<HashMap<(ClaudeModel, ClaudeEffort, ClaudeProfile), Arc<ClaudeCode>>>,
}

impl AskRunners {
    #[must_use]
    pub fn new() -> Self {
        Self {
            by_choice: Mutex::new(HashMap::new()),
        }
    }

    /// The runner the settings name.
    ///
    /// # Errors
    /// [`AskFailure::NoProvider`] when no provider is set, [`AskFailure::ProviderHasNoRunner`]
    /// for one with no runner, or [`AskFailure::UnknownModel`] when `llm.model` is not a Claude
    /// model.
    pub fn for_settings(&self, settings: &Settings) -> Result<Arc<ClaudeCode>, AskFailure> {
        match settings.llm.provider {
            Some(LlmProvider::ClaudeCode) => {}
            None => return Err(AskFailure::NoProvider),
            Some(provider @ (LlmProvider::Anthropic | LlmProvider::OpenaiCompatible)) => {
                return Err(AskFailure::ProviderHasNoRunner(provider));
            }
        }
        let model = match settings.llm.model.as_deref() {
            None => ClaudeModel::default(),
            Some(name) => name.parse().map_err(|_unknown| AskFailure::UnknownModel)?,
        };
        let profile = ClaudeProfile::from_config_dir(settings.llm.claude_config_dir.as_deref());
        let mut by_choice = self
            .by_choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        by_choice.retain(|(_, _, kept_profile), _| *kept_profile == profile);
        let effort = lifefs_meetings::claude_effort(settings);
        let runner = by_choice
            .entry((model, effort, profile.clone()))
            .or_insert_with(|| Arc::new(ClaudeCode::new(model, profile).with_effort(effort)));
        Ok(Arc::clone(runner))
    }
}

impl Default for AskRunners {
    fn default() -> Self {
        Self::new()
    }
}
