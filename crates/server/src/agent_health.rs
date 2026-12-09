//! The summary runner's health for the tray. A check is a model call that takes seconds and
//! costs tokens, so the server runs at most one at a time, keeps the result for `FRESH_FOR`, and
//! the route answers at once from what it has while a new check runs in the background.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_agents::{ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile, RunnerKind, check};
use tokio::time::Instant;

use crate::routes::settings::{AgentBilling, AgentHealthView, AgentStatus, agent_status};

const FRESH_FOR: Duration = Duration::from_mins(5);

/// What a check runs: the model, the effort the pipeline sends, and the profile it signs in
/// with. A result for one target never answers for another, so a profile change shows "checking"
/// until its own check finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthTarget {
    pub model: ClaudeModel,
    pub effort: ClaudeEffort,
    pub profile: ClaudeProfile,
}

#[derive(Debug, Clone)]
struct Checked {
    target: HealthTarget,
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
        target: HealthTarget,
        now: Instant,
        at: Timestamp,
    },
    Finished(Checked),
    /// The check task panicked, or settings changed: the next ask starts a fresh check.
    Dropped,
}

impl AgentCheck {
    /// The next state, and the target to check when a new check must start.
    fn step(self, event: CheckEvent) -> (Self, Option<HealthTarget>) {
        match (self, event) {
            (Self::Checked(checked), CheckEvent::Asked { target, now, .. })
                if checked.target == target
                    && now.saturating_duration_since(checked.finished) < FRESH_FOR =>
            {
                (Self::Checked(checked), None)
            }
            (running @ Self::Running { .. }, CheckEvent::Asked { .. }) => (running, None),
            (Self::NotRun, CheckEvent::Asked { target, at, .. }) => (
                Self::Running {
                    started_at: at,
                    last: None,
                },
                Some(target),
            ),
            (Self::Checked(checked), CheckEvent::Asked { target, at, .. }) => (
                Self::Running {
                    started_at: at,
                    last: Some(checked),
                },
                Some(target),
            ),
            (
                Self::NotRun | Self::Running { .. } | Self::Checked(_),
                CheckEvent::Finished(done),
            ) => (Self::Checked(done), None),
            (Self::NotRun | Self::Running { .. } | Self::Checked(_), CheckEvent::Dropped) => {
                (Self::NotRun, None)
            }
        }
    }

    /// What the route answers for `target`. A result for another target is never shown.
    fn view(&self, target: &HealthTarget) -> AgentHealthView {
        let shown = match self {
            Self::NotRun => None,
            Self::Running { last, .. } => last.as_ref(),
            Self::Checked(checked) => Some(checked),
        };
        match (shown, self) {
            (Some(checked), _) if checked.target == *target => checked.view.clone(),
            (_, Self::Running { started_at, .. }) => checking(*started_at),
            (_, Self::NotRun | Self::Checked(_)) => checking(Timestamp::now()),
        }
    }
}

fn checking(started_at: Timestamp) -> AgentHealthView {
    AgentHealthView {
        runner: RunnerKind::ClaudeCode.as_str().to_owned(),
        status: AgentStatus::Checking,
        checked_at: started_at,
        billing: None,
    }
}

/// Shared by every request; the check task holds a clone.
#[derive(Debug, Default)]
pub struct AgentHealthCache {
    check: Mutex<Guarded>,
}

/// The state, and which check may still write it. A reset bumps `generation`, so a check that
/// started before the reset cannot store its stale answer, such as `signed_out`.
#[derive(Debug, Default)]
struct Guarded {
    generation: u64,
    state: AgentCheck,
}

impl AgentHealthCache {
    /// The newest health for `target`, starting a background check when it is missing or older
    /// than `FRESH_FOR`. Never waits on the check.
    pub fn current(self: &Arc<Self>, target: &HealthTarget) -> AgentHealthView {
        let started = self.apply(CheckEvent::Asked {
            target: target.clone(),
            now: Instant::now(),
            at: Timestamp::now(),
        });
        if let Some((checking_target, generation)) = started {
            let cache = Arc::clone(self);
            let task = tokio::spawn(async move {
                let runner =
                    ClaudeCode::new(checking_target.model, checking_target.profile.clone())
                        .with_effort(checking_target.effort);
                let health = check(&runner).await;
                // No model call; a failed read leaves the billing unknown and the check stands.
                let billing = runner.billing().await.ok().map(AgentBilling::from);
                let view = AgentHealthView {
                    runner: health.runner.as_str().to_owned(),
                    status: agent_status(health.outcome),
                    checked_at: health.checked_at,
                    billing,
                };
                Checked {
                    target: checking_target,
                    view,
                    finished: Instant::now(),
                }
            });
            // A panic in the check must not leave the cache on "checking" for good.
            tokio::spawn(async move {
                let event = match task.await {
                    Ok(checked) => CheckEvent::Finished(checked),
                    Err(_panicked) => CheckEvent::Dropped,
                };
                cache.apply_if_current(generation, event);
            });
        }
        self.check
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state
            .view(target)
    }

    /// Forgets the result and lets any running check finish unseen. Called when settings change,
    /// since the runner's sign-in or model may differ now.
    pub fn reset(&self) {
        let mut guarded = self.check.lock().unwrap_or_else(PoisonError::into_inner);
        guarded.generation += 1;
        guarded.state = AgentCheck::NotRun;
    }

    fn apply(&self, event: CheckEvent) -> Option<(HealthTarget, u64)> {
        let mut guarded = self.check.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, started) = std::mem::take(&mut guarded.state).step(event);
        guarded.state = next;
        started.map(|target| (target, guarded.generation))
    }

    fn apply_if_current(&self, generation: u64, event: CheckEvent) {
        let mut guarded = self.check.lock().unwrap_or_else(PoisonError::into_inner);
        if guarded.generation != generation {
            return;
        }
        let (next, _started) = std::mem::take(&mut guarded.state).step(event);
        guarded.state = next;
    }
}
