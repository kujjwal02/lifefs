//! `lifefs agents check`: one tiny typed call through the claude-code runner.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_agents::{
    ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile, HealthOutcome, RunnerHealth, check,
};

use crate::ist::ist_time;
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct AgentsCheck {
    /// The model alias: opus, sonnet or haiku.
    #[arg(long, default_value = "sonnet", value_parser = parse_model)]
    model: ClaudeModel,
    /// The Claude Code profile folder, as `llm.claude_config_dir` sets it. Absent: the default
    /// profile.
    #[arg(long, value_parser = parse_config_dir)]
    claude_config_dir: Option<PathBuf>,
    /// The `--effort` the call sends, as `llm.effort` sets it: low, medium or high. Absent: no
    /// flag, Claude Code's own default.
    #[arg(long, value_enum)]
    effort: Option<EffortArg>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum EffortArg {
    Low,
    Medium,
    High,
}

const fn claude_effort(effort: Option<EffortArg>) -> ClaudeEffort {
    match effort {
        None => ClaudeEffort::Default,
        Some(EffortArg::Low) => ClaudeEffort::Low,
        Some(EffortArg::Medium) => ClaudeEffort::Medium,
        Some(EffortArg::High) => ClaudeEffort::High,
    }
}

fn parse_model(text: &str) -> Result<ClaudeModel, lifefs_agents::UnknownClaudeModel> {
    text.parse()
}

// `claude` runs in an empty temp folder, so a relative folder would name the wrong profile.
fn parse_config_dir(text: &str) -> Result<PathBuf, String> {
    let folder = PathBuf::from(text);
    if folder.is_absolute() {
        Ok(folder)
    } else {
        Err(format!("`{text}` is not an absolute path"))
    }
}

impl RunCommand for AgentsCheck {
    async fn run(self, _context: &Context) -> anyhow::Result<ExitCode> {
        let runner = ClaudeCode::new(
            self.model,
            ClaudeProfile::from_config_dir(self.claude_config_dir.as_deref()),
        )
        .with_effort(claude_effort(self.effort));
        let health = check(&runner).await;
        writeln!(std::io::stdout().lock(), "{}", health_line(&health))?;
        Ok(match health.outcome {
            HealthOutcome::Ready => ExitCode::SUCCESS,
            HealthOutcome::Failing(_) => ExitCode::FAILURE,
        })
    }
}

/// `claude-code (sonnet) at 2026-11-18 21:26:17 IST: ok in 2601 ms`. The runner's own
/// `Display` uses the system zone, which is UTC on a server.
fn health_line(health: &RunnerHealth) -> String {
    let head = format!(
        "{} ({}) at {}",
        health.runner.as_str(),
        health.model,
        ist_time(health.checked_at)
    );
    match health.outcome {
        HealthOutcome::Ready => format!("{head}: ok in {} ms", health.duration_ms),
        HealthOutcome::Failing(failure) => format!(
            "{head}: failed after {} ms: {failure} [{}]",
            health.duration_ms,
            failure.code()
        ),
    }
}
