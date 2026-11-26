//! The `claude-code` runner: a signed-in Claude Code CLI, billed to the user's Claude plan. One
//! `claude -p` process per call.

mod session;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Instant as StdInstant;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use tokio::process::Command;
use tokio::time::Instant;

use crate::environment::{self, EnvironmentCell, LoginEnvironment};
use crate::failure::{AgentFailure, Failure};
use crate::reply;
use crate::{AgentRunner, RunnerKind};
use session::{Session, TokenUsage};

// Any of these makes Claude Code bill an API account instead of the plan, or sends the prompt to
// another endpoint. A login shell often exports one for other tools.
const ROUTING_ENV_VARS: [&str; 9] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
];

/// The Claude Code model aliases. Each follows the newest model of its family.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ClaudeModel {
    Opus,
    #[default]
    Sonnet,
    Haiku,
}

impl ClaudeModel {
    /// The alias `claude --model` takes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Sonnet => "sonnet",
            Self::Haiku => "haiku",
        }
    }

    /// The context window, in tokens, of the model the alias runs. A bare alias, without the
    /// `[1m]` suffix, gets the 200,000-token window in Claude Code for every family.
    const fn context_window_tokens(self) -> u32 {
        match self {
            Self::Opus | Self::Sonnet | Self::Haiku => 200_000,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("claude model `{0}` is not known; valid options: opus, sonnet, haiku")]
pub struct UnknownClaudeModel(String);

impl FromStr for ClaudeModel {
    type Err = UnknownClaudeModel;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "opus" => Ok(Self::Opus),
            "sonnet" => Ok(Self::Sonnet),
            "haiku" => Ok(Self::Haiku),
            other => Err(UnknownClaudeModel(other.to_owned())),
        }
    }
}

/// The Claude Code profile a run signs in with. A profile is a config folder with its own login
/// and plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ClaudeProfile {
    /// Claude Code's own default profile, or the one the login shell exports.
    #[default]
    Default,
    /// The profile in this folder, passed as `CLAUDE_CONFIG_DIR`.
    ConfigDir(PathBuf),
}

impl ClaudeProfile {
    /// The profile a settings folder names. No folder means the default profile.
    #[must_use]
    pub fn from_config_dir(config_dir: Option<&Path>) -> Self {
        config_dir.map_or(Self::Default, |folder| {
            Self::ConfigDir(folder.to_path_buf())
        })
    }
}

/// How hard the model thinks before it replies, as `claude --effort` takes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ClaudeEffort {
    /// Claude Code's own default for the model: no `--effort` flag.
    #[default]
    Default,
    Low,
    Medium,
    High,
}

/// The one mapping from `llm.effort` to the flag: every Claude Code runner the settings start
/// takes its effort through it.
impl From<Option<lifefs_settings::Effort>> for ClaudeEffort {
    fn from(effort: Option<lifefs_settings::Effort>) -> Self {
        match effort {
            None => Self::Default,
            Some(lifefs_settings::Effort::Low) => Self::Low,
            Some(lifefs_settings::Effort::Medium) => Self::Medium,
            Some(lifefs_settings::Effort::High) => Self::High,
        }
    }
}

impl ClaudeEffort {
    /// The level `claude --effort` takes. `None` leaves the flag out.
    const fn flag_value(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
        }
    }
}

/// Which `claude` binary a run starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ClaudeBinary {
    /// The first `claude` in the login `PATH`, then in the standard install folders.
    #[default]
    FromLoginPath,
    /// This file, for an install outside those folders.
    At(PathBuf),
}

/// Runs calls through the `claude` CLI with the login shell's environment.
#[derive(Debug)]
pub struct ClaudeCode {
    model: ClaudeModel,
    profile: ClaudeProfile,
    effort: ClaudeEffort,
    binary: ClaudeBinary,
    environment: EnvironmentCell,
}

impl ClaudeCode {
    #[must_use]
    pub fn new(model: ClaudeModel, profile: ClaudeProfile) -> Self {
        Self {
            model,
            profile,
            effort: ClaudeEffort::default(),
            binary: ClaudeBinary::default(),
            environment: EnvironmentCell::new(),
        }
    }

    /// The same runner with `--effort` set from `effort`.
    #[must_use]
    pub fn with_effort(mut self, effort: ClaudeEffort) -> Self {
        self.effort = effort;
        self
    }

    /// The same runner, started from `binary`.
    #[must_use]
    pub fn with_binary(mut self, binary: ClaudeBinary) -> Self {
        self.binary = binary;
        self
    }

    /// The binary to start. A configured file that is gone is `NotInstalled`, never a silent
    /// fall back to another install with another sign-in.
    fn binary_path(&self, environment: &LoginEnvironment) -> Result<PathBuf, Failure> {
        match &self.binary {
            ClaudeBinary::FromLoginPath => {
                environment::locate(environment, "claude").ok_or(Failure::NotInstalled)
            }
            ClaudeBinary::At(path) if path.is_file() => Ok(path.clone()),
            ClaudeBinary::At(_) => Err(Failure::NotInstalled),
        }
    }

    fn command(
        &self,
        environment: &LoginEnvironment,
        work_dir: &Path,
        system: &str,
        schema: &str,
    ) -> Result<Command, Failure> {
        let mut command = Command::new(self.binary_path(environment)?);
        environment.apply(&mut command);
        for name in ROUTING_ENV_VARS {
            command.env_remove(name);
        }
        match &self.profile {
            ClaudeProfile::Default => {}
            ClaudeProfile::ConfigDir(folder) => {
                command.env("CLAUDE_CONFIG_DIR", folder);
            }
        }
        command
            .args(["-p", "--model", self.model.as_str()])
            .args(["--tools", "", "--safe-mode", "--setting-sources", ""])
            .args(["--no-session-persistence"])
            .args(["--input-format", "stream-json"])
            .args(["--output-format", "stream-json", "--verbose"])
            .args(["--system-prompt", system])
            .args(["--json-schema", schema])
            .current_dir(work_dir);
        if let Some(level) = self.effort.flag_value() {
            command.args(["--effort", level]);
        }
        Ok(command)
    }

    async fn run<T: DeserializeOwned>(
        &self,
        system: &str,
        schema: &str,
        envelope: &serde_json::Value,
        deadline: Instant,
        usage: &mut TokenUsage,
    ) -> Result<T, Failure> {
        let environment = self
            .environment
            .current()
            .await
            .map_err(Failure::Environment)?;
        // An empty folder, so Claude Code finds no project files or CLAUDE.md to read.
        let work_dir = tempfile::Builder::new()
            .prefix("lifefs-claude-")
            .tempdir()
            .map_err(|_| Failure::Exited)?;
        let command = self.command(&environment, work_dir.path(), system, schema)?;
        let mut session = Session::open(command, deadline)?;
        let first = session.exchange(&envelope.to_string(), usage).await?;
        match reply::parse(first) {
            Ok(value) => Ok(value),
            Err(problem) => {
                let second = session
                    .exchange(&reply::repair_message(&problem), usage)
                    .await?;
                reply::parse(second).map_err(|_| Failure::InvalidReply)
            }
        }
    }
}

impl AgentRunner for ClaudeCode {
    fn kind(&self) -> RunnerKind {
        RunnerKind::ClaudeCode
    }

    fn model(&self) -> &str {
        self.model.as_str()
    }

    fn context_window_tokens(&self) -> u32 {
        self.model.context_window_tokens()
    }

    async fn run_typed<T>(
        &self,
        system: &str,
        envelope: &serde_json::Value,
        deadline: Instant,
    ) -> Result<T, AgentFailure>
    where
        T: JsonSchema + DeserializeOwned + Send,
    {
        let started = StdInstant::now();
        let mut usage = TokenUsage::default();
        let outcome = self
            .run(
                system,
                &draft07_schema::<T>(),
                envelope,
                deadline,
                &mut usage,
            )
            .await;
        let call = CallRecord {
            runner: self.kind(),
            model: self.model.as_str(),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            usage,
        };
        match &outcome {
            Ok(_) => log_call_done(&call),
            Err(failure) => log_call_failed(&call, *failure),
        }
        outcome.map_err(|failure| AgentFailure {
            runner: self.kind(),
            model: self.model().to_owned(),
            failure,
        })
    }
}

// Claude Code's validator rejects the draft 2020-12 meta-schema id that schemars writes by
// default, and accepts draft-07.
fn draft07_schema<T: JsonSchema>() -> String {
    schemars::generate::SchemaSettings::draft07()
        .into_generator()
        .into_root_schema_for::<T>()
        .as_value()
        .to_string()
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
/// What one finished call logs. The model name is a closed `ClaudeModel` alias, not content.
struct CallRecord<'a> {
    runner: RunnerKind,
    model: &'a str,
    duration_ms: u64,
    usage: TokenUsage,
}

fn log_call_done(call: &CallRecord<'_>) {
    tracing::info!(
        agent.runner = call.runner.as_str(),
        gen_ai.request.model = call.model,
        gen_ai.usage.input_tokens = call.usage.input_tokens,
        gen_ai.usage.output_tokens = call.usage.output_tokens,
        duration_ms = call.duration_ms,
        "claude code call done"
    );
}

fn log_call_failed(call: &CallRecord<'_>, failure: Failure) {
    tracing::warn!(
        agent.runner = call.runner.as_str(),
        gen_ai.request.model = call.model,
        gen_ai.usage.input_tokens = call.usage.input_tokens,
        gen_ai.usage.output_tokens = call.usage.output_tokens,
        duration_ms = call.duration_ms,
        error.kind = failure.code(),
        "claude code call failed"
    );
}
