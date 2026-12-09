//! `lifefs agents check`: one tiny typed call through the claude-code runner.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_agents::{
    ClaudeBilling, ClaudeCode, ClaudeEffort, ClaudeModel, ClaudeProfile, HealthOutcome, check,
};
use lifefs_settings::Effort;

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone_or_utc;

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
    #[arg(long, value_parser = parse_effort)]
    effort: Option<Effort>,
}

fn parse_effort(text: &str) -> Result<Effort, String> {
    text.parse()
        .map_err(|_unknown| format!("effort: `{text}` is not one of low, medium, high"))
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
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let zone = server_zone_or_utc(context).await?;
        let runner = ClaudeCode::new(
            self.model,
            ClaudeProfile::from_config_dir(self.claude_config_dir.as_deref()),
        )
        .with_effort(ClaudeEffort::from(self.effort));
        let health = check(&runner).await;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", health.line(&zone))?;
        // A plan or a signed-out CLI is no warning; an API account bills every run, so it is
        // one, and never a failure. A status that cannot be read says nothing about the check.
        match runner.billing().await {
            Ok(ClaudeBilling::Plan) => writeln!(out, "billing: Claude plan")?,
            Ok(ClaudeBilling::ApiAccount) => writeln!(
                out,
                "warning: billing: runs bill an API account, not a Claude plan"
            )?,
            Ok(ClaudeBilling::SignedOut) => writeln!(out, "billing: signed out")?,
            Err(failure) => writeln!(out, "billing: unknown ({failure})")?,
        }
        Ok(match health.outcome {
            HealthOutcome::Ready => ExitCode::SUCCESS,
            HealthOutcome::Failing(_) => ExitCode::FAILURE,
        })
    }
}
