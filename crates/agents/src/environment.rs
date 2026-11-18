//! The login shell environment every runner process gets. A launchd agent or a login item starts
//! with an almost empty environment, so `claude` and the tools it needs are not on its `PATH`.
//! Values are never formatted or logged.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::failure::EnvironmentFailure;

const MARKER: &[u8] = b"\nLIFEFS_LOGIN_ENV_V1\0";
// Shell startup files that take longer than this are stuck on a prompt or the network.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_KEYS: usize = 4096;
const USER_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// An environment snapshot from a login shell. Debug output hides every key and value.
pub(crate) struct LoginEnvironment(BTreeMap<OsString, OsString>);

impl std::fmt::Debug for LoginEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LoginEnvironment([redacted])")
    }
}

impl LoginEnvironment {
    /// Runs `$SHELL -l -i -c` once and reads the environment it prints after a marker. The marker
    /// skips whatever the startup files print first.
    async fn capture() -> Result<Self, EnvironmentFailure> {
        let shell = std::env::var_os("SHELL").map_or_else(default_shell, PathBuf::from);
        if !shell.is_absolute() {
            return Err(EnvironmentFailure::ShellNotAbsolute);
        }
        let mut child = Command::new(&shell)
            .current_dir("/")
            .args([
                "-l",
                "-i",
                "-c",
                "printf '\\nLIFEFS_LOGIN_ENV_V1\\0'; /usr/bin/env -0",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| EnvironmentFailure::ShellFailed)?;
        let stdout = child.stdout.take().ok_or(EnvironmentFailure::ShellFailed)?;
        let mut output = Vec::new();
        let status = tokio::time::timeout(CAPTURE_TIMEOUT, async {
            stdout
                .take(MAX_OUTPUT_BYTES + 1)
                .read_to_end(&mut output)
                .await?;
            child.wait().await
        })
        .await
        .map_err(|_| EnvironmentFailure::Timeout)?
        .map_err(|_| EnvironmentFailure::ShellFailed)?;
        if !status.success() {
            return Err(EnvironmentFailure::ShellFailed);
        }
        if output.len() as u64 > MAX_OUTPUT_BYTES {
            return Err(EnvironmentFailure::Malformed);
        }
        let mut environment = Self::parse(&output)?;
        environment.fill_user().await?;
        Ok(environment)
    }

    /// Claude Code finds its sign-in in the macOS keychain by `USER`, and a login shell started
    /// with an empty environment does not set it. `id` reads the process's own uid.
    async fn fill_user(&mut self) -> Result<(), EnvironmentFailure> {
        if self.0.contains_key(OsStr::new("USER")) {
            return Ok(());
        }
        let output = tokio::time::timeout(
            USER_LOOKUP_TIMEOUT,
            Command::new("/usr/bin/id")
                .arg("-un")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| EnvironmentFailure::NoUser)?
        .map_err(|_| EnvironmentFailure::NoUser)?;
        let name = output.stdout.trim_ascii();
        if !output.status.success() || name.is_empty() {
            return Err(EnvironmentFailure::NoUser);
        }
        self.0
            .insert(OsString::from("USER"), OsString::from_vec(name.to_vec()));
        Ok(())
    }

    fn parse(output: &[u8]) -> Result<Self, EnvironmentFailure> {
        let mut starts = output
            .windows(MARKER.len())
            .enumerate()
            .filter_map(|(index, window)| (window == MARKER).then_some(index));
        let (Some(start), None) = (starts.next(), starts.next()) else {
            return Err(EnvironmentFailure::Malformed);
        };
        let body = output
            .get(start + MARKER.len()..)
            .and_then(|body| body.strip_suffix(b"\0"))
            .ok_or(EnvironmentFailure::Malformed)?;
        let mut variables = BTreeMap::new();
        for record in body.split(|byte| *byte == 0) {
            let (key, value) = split_record(record).ok_or(EnvironmentFailure::Malformed)?;
            let previous = variables.insert(
                OsString::from_vec(key.to_vec()),
                OsString::from_vec(value.to_vec()),
            );
            if previous.is_some() || variables.len() > MAX_KEYS {
                return Err(EnvironmentFailure::Malformed);
            }
        }
        if !variables.contains_key(OsStr::new("PATH")) {
            return Err(EnvironmentFailure::NoPath);
        }
        Ok(Self(variables))
    }

    pub(crate) fn get(&self, key: &str) -> Option<&OsStr> {
        self.0.get(OsStr::new(key)).map(OsString::as_os_str)
    }

    /// Replaces the command's whole environment with this one.
    pub(crate) fn apply(&self, command: &mut Command) {
        command.env_clear().envs(&self.0);
    }
}

// launchd sets no SHELL for some agents; these are the platform login shells.
fn default_shell() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/bin/zsh")
    } else {
        PathBuf::from("/bin/sh")
    }
}

/// Splits `KEY=value` at the first `=`. A key is a shell identifier.
fn split_record(record: &[u8]) -> Option<(&[u8], &[u8])> {
    let separator = record.iter().position(|byte| *byte == b'=')?;
    let (key, value) = (record.get(..separator)?, record.get(separator + 1..)?);
    let is_identifier = key.first().is_some_and(|first| !first.is_ascii_digit())
        && key
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    is_identifier.then_some((key, value))
}

/// Whether the login environment is known. Capture runs on the first call that needs it, and
/// again after a refresh. A failure stays until a refresh, so a broken shell file costs one
/// 30 s capture, not one per call.
#[derive(Debug)]
pub(crate) enum AgentEnvironment {
    Unknown,
    Captured(Arc<LoginEnvironment>),
    Failed(EnvironmentFailure),
}

#[derive(Debug)]
pub(crate) enum EnvironmentEvent {
    CaptureSucceeded(Arc<LoginEnvironment>),
    CaptureFailed(EnvironmentFailure),
    RefreshRequested,
}

#[derive(Debug, thiserror::Error)]
#[error("agent environment: {event} is not allowed in state {from}")]
pub(crate) struct TransitionError {
    from: &'static str,
    event: &'static str,
}

impl AgentEnvironment {
    /// Legal transitions:
    ///
    /// | From | Event | To |
    /// |---|---|---|
    /// | `Unknown` | `CaptureSucceeded` | `Captured` |
    /// | `Unknown` | `CaptureFailed` | `Failed` |
    /// | any | `RefreshRequested` | `Unknown` |
    fn step(self, event: EnvironmentEvent) -> Result<Self, TransitionError> {
        match (self, event) {
            (Self::Unknown, EnvironmentEvent::CaptureSucceeded(environment)) => {
                Ok(Self::Captured(environment))
            }
            (Self::Unknown, EnvironmentEvent::CaptureFailed(failure)) => Ok(Self::Failed(failure)),
            (
                Self::Unknown | Self::Captured(_) | Self::Failed(_),
                EnvironmentEvent::RefreshRequested,
            ) => Ok(Self::Unknown),
            (
                from @ (Self::Captured(_) | Self::Failed(_)),
                event
                @ (EnvironmentEvent::CaptureSucceeded(_) | EnvironmentEvent::CaptureFailed(_)),
            ) => Err(TransitionError {
                from: from.name(),
                event: event.name(),
            }),
        }
    }

    const fn name(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Captured(_) => "captured",
            Self::Failed(_) => "failed",
        }
    }
}

impl EnvironmentEvent {
    const fn name(&self) -> &'static str {
        match self {
            Self::CaptureSucceeded(_) => "capture_succeeded",
            Self::CaptureFailed(_) => "capture_failed",
            Self::RefreshRequested => "refresh_requested",
        }
    }
}

/// The one owner of a runner's `AgentEnvironment`. The lock is held through a capture, so
/// concurrent calls wait for one capture instead of starting their own.
#[derive(Debug)]
pub(crate) struct EnvironmentCell(Mutex<AgentEnvironment>);

impl EnvironmentCell {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(AgentEnvironment::Unknown))
    }

    /// The captured environment, capturing it first when it is unknown.
    pub(crate) async fn current(&self) -> Result<Arc<LoginEnvironment>, EnvironmentFailure> {
        let mut state = self.0.lock().await;
        match &*state {
            AgentEnvironment::Captured(environment) => return Ok(Arc::clone(environment)),
            AgentEnvironment::Failed(failure) => return Err(*failure),
            AgentEnvironment::Unknown => {}
        }
        let event = match LoginEnvironment::capture().await {
            Ok(environment) => EnvironmentEvent::CaptureSucceeded(Arc::new(environment)),
            Err(failure) => EnvironmentEvent::CaptureFailed(failure),
        };
        apply_event(&mut state, event);
        match &*state {
            AgentEnvironment::Captured(environment) => Ok(Arc::clone(environment)),
            AgentEnvironment::Failed(failure) => Err(*failure),
            AgentEnvironment::Unknown => Err(EnvironmentFailure::ShellFailed),
        }
    }

    /// Forgets the captured environment or its failure. The next call captures it again.
    pub(crate) async fn refresh(&self) {
        apply_event(
            &mut *self.0.lock().await,
            EnvironmentEvent::RefreshRequested,
        );
    }
}

fn apply_event(state: &mut AgentEnvironment, event: EnvironmentEvent) {
    let from = state.name();
    match std::mem::replace(state, AgentEnvironment::Unknown).step(event) {
        Ok(next) => {
            log_transition(from, next.name());
            *state = next;
        }
        // `current` and `refresh` send only legal events, so this logs a bug in this module.
        Err(_) => log_illegal_transition(from),
    }
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_transition(from: &'static str, to: &'static str) {
    tracing::info!(
        lifecycle.name = "agent_environment",
        lifecycle.from = from,
        lifecycle.to = to,
        "agent environment changed"
    );
}

fn log_illegal_transition(from: &'static str) {
    tracing::error!(
        lifecycle.name = "agent_environment",
        lifecycle.from = from,
        "illegal agent environment transition"
    );
}

/// The first `name` file in the login `PATH`, then in the standard install folders a login
/// shell may leave off its `PATH`.
pub(crate) fn locate(environment: &LoginEnvironment, name: &str) -> Option<PathBuf> {
    let path_dirs = environment
        .get("PATH")
        .map(|path| std::env::split_paths(path).collect::<Vec<_>>())
        .unwrap_or_default();
    let home_bin = environment
        .get("HOME")
        .map(|home| Path::new(home).join(".local/bin"));
    let install_dirs = [
        home_bin,
        Some(PathBuf::from("/opt/homebrew/bin")),
        Some(PathBuf::from("/usr/local/bin")),
    ];
    path_dirs
        .into_iter()
        .chain(install_dirs.into_iter().flatten())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}
