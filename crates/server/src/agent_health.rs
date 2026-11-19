//! The summary runner's health for the tray. A check is a model call that takes seconds and
//! costs tokens, so the server runs at most one at a time, keeps the result for `FRESH_FOR`, and
//! the route answers at once from what it has while a new check runs in the background.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_agents::{AgentRunner as _, ClaudeCode, ClaudeModel, check};
use tokio::time::Instant;

use crate::routes::settings::{AgentHealthView, AgentStatus, agent_status};

const FRESH_FOR: Duration = Duration::from_mins(5);

#[derive(Debug, Clone)]
struct Checked {
    model: ClaudeModel,
    view: AgentHealthView,
    finished: Instant,
}

/// The check's lifecycle.
#[derive(Debug, Clone, Default)]
enum AgentCheck {
    #[default]
    NotRun,
    /// One check at a time: a model change while one runs starts the next check after it.
    Running {
        started_at: Timestamp,
        /// The last result, still shown while the new check runs.
        last: Option<Checked>,
    },
    Checked(Checked),
}

enum CheckEvent {
    Asked {
        model: ClaudeModel,
        now: Instant,
        at: Timestamp,
    },
    Finished(Checked),
}

impl AgentCheck {
    /// The next state, and the model to check when a new check must start.
    fn step(self, event: CheckEvent) -> (Self, Option<ClaudeModel>) {
        match (self, event) {
            (Self::Checked(checked), CheckEvent::Asked { model, now, .. })
                if checked.model == model
                    && now.saturating_duration_since(checked.finished) < FRESH_FOR =>
            {
                (Self::Checked(checked), None)
            }
            (running @ Self::Running { .. }, CheckEvent::Asked { .. }) => (running, None),
            (Self::NotRun, CheckEvent::Asked { model, at, .. }) => (
                Self::Running {
                    started_at: at,
                    last: None,
                },
                Some(model),
            ),
            (Self::Checked(checked), CheckEvent::Asked { model, at, .. }) => (
                Self::Running {
                    started_at: at,
                    last: Some(checked),
                },
                Some(model),
            ),
            (
                Self::NotRun | Self::Running { .. } | Self::Checked(_),
                CheckEvent::Finished(done),
            ) => (Self::Checked(done), None),
        }
    }

    /// What the route answers for `model`. A result for another model is never shown.
    fn view(&self, model: ClaudeModel) -> AgentHealthView {
        let shown = match self {
            Self::NotRun => None,
            Self::Running { last, .. } => last.as_ref(),
            Self::Checked(checked) => Some(checked),
        };
        match (shown, self) {
            (Some(checked), _) if checked.model == model => checked.view.clone(),
            (_, Self::Running { started_at, .. }) => checking(model, *started_at),
            (_, Self::NotRun | Self::Checked(_)) => checking(model, Timestamp::now()),
        }
    }
}

fn checking(model: ClaudeModel, started_at: Timestamp) -> AgentHealthView {
    AgentHealthView {
        runner: ClaudeCode::new(model).kind().as_str().to_owned(),
        status: AgentStatus::Checking,
        checked_at: started_at,
    }
}

/// Shared by every request; the check task holds a clone.
#[derive(Debug, Default)]
pub struct AgentHealthCache {
    check: Mutex<AgentCheck>,
}

impl AgentHealthCache {
    /// The newest health for `model`, starting a background check when it is missing or older
    /// than `FRESH_FOR`. Never waits on the check.
    pub fn current(self: &Arc<Self>, model: ClaudeModel) -> AgentHealthView {
        let started = self.apply(CheckEvent::Asked {
            model,
            now: Instant::now(),
            at: Timestamp::now(),
        });
        if let Some(model) = started {
            let cache = Arc::clone(self);
            tokio::spawn(async move {
                let health = check(&ClaudeCode::new(model)).await;
                let view = AgentHealthView {
                    runner: health.runner.as_str().to_owned(),
                    status: agent_status(health.outcome),
                    checked_at: health.checked_at,
                };
                cache.apply(CheckEvent::Finished(Checked {
                    model,
                    view,
                    finished: Instant::now(),
                }));
            });
        }
        self.check
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .view(model)
    }

    fn apply(&self, event: CheckEvent) -> Option<ClaudeModel> {
        let mut check = self.check.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, started) = std::mem::take(&mut *check).step(event);
        *check = next;
        started
    }
}
