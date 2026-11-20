//! The Postgres client tools: `pg_dump`, `createdb`, `pg_restore`, `dropdb`. Each is found once
//! when the service starts and runs with an argument list, never a shell string. A failed run
//! keeps a capped tail of the tool's stderr for the stored failure text. That tail can quote
//! stored rows, so it never reaches a log or an error that is logged.

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::AsyncReadExt as _;
use tokio::process::{ChildStderr, Command};

use crate::connection::{PasswordFile, PgTarget};
use crate::scratch::{DropRefused, ScratchDatabase, ScratchOwner};

/// A dump or restore of the whole store; a tool still running after this is stuck.
const PG_TOOL_TIMEOUT_MS: u64 = 600_000;
const STDERR_TAIL_LINES: usize = 20;
const STDERR_TAIL_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PgTool {
    Dump,
    CreateDatabase,
    Restore,
    DropDatabase,
}

impl PgTool {
    const ALL: [Self; 4] = [
        Self::Dump,
        Self::CreateDatabase,
        Self::Restore,
        Self::DropDatabase,
    ];

    pub(crate) const fn program(self) -> &'static str {
        match self {
            Self::Dump => "pg_dump",
            Self::CreateDatabase => "createdb",
            Self::Restore => "pg_restore",
            Self::DropDatabase => "dropdb",
        }
    }
}

/// A tool that is not in the tool folder, or not on `PATH` when no folder is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "{tool} was not found {where_looked}; install the Postgres client tools or set the tool folder, then restart"
)]
pub struct ToolMissing {
    pub tool: &'static str,
    pub where_looked: &'static str,
}

/// A failed tool run. The text holds the tool name, its exit and its stderr tail.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PgToolError {
    #[error("{} could not start: {kind:?}", .tool.program())]
    Spawn {
        tool: PgTool,
        kind: std::io::ErrorKind,
    },
    #[error("{} could not be waited on: {kind:?}", .tool.program())]
    Wait {
        tool: PgTool,
        kind: std::io::ErrorKind,
    },
    #[error("{} ended with {status}: {stderr_tail}", .tool.program())]
    Exit {
        tool: PgTool,
        status: ExitStatus,
        stderr_tail: String,
    },
    #[error("{} ran longer than {timeout_ms} ms", .tool.program())]
    Timeout { tool: PgTool, timeout_ms: u64 },
    #[error("the scratch database was not dropped: {0}")]
    DropRefused(#[from] DropRefused),
}

impl PgToolError {
    /// A closed code for logs. The tool's stderr never goes with it.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "tool_spawn",
            Self::Wait { .. } => "tool_wait",
            Self::Exit { .. } => "tool_exit",
            Self::Timeout { .. } => "tool_timeout",
            Self::DropRefused(_) => "drop_refused",
        }
    }
}

/// The four tools, as absolute paths.
#[derive(Debug, Clone)]
pub(crate) struct PgTools {
    programs: [PathBuf; 4],
}

fn is_executable(candidate: &Path) -> bool {
    std::fs::metadata(candidate)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

// Hand-written rather than the `which` crate: the lookup is one join and one mode check per
// folder, and the crate would add four packages to the lock file.
fn find(tool: PgTool, tool_dir: Option<&Path>) -> Result<PathBuf, ToolMissing> {
    let folders: Vec<PathBuf> = match tool_dir {
        Some(folder) => vec![folder.to_path_buf()],
        None => std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default(),
    };
    folders
        .iter()
        .map(|folder| folder.join(tool.program()))
        .find(|candidate| is_executable(candidate))
        .ok_or(ToolMissing {
            tool: tool.program(),
            where_looked: if tool_dir.is_some() {
                "in the tool folder"
            } else {
                "on PATH"
            },
        })
}

impl PgTools {
    pub(crate) fn find_all(tool_dir: Option<&Path>) -> Result<Self, ToolMissing> {
        let [dump, create, restore, drop] = PgTool::ALL.map(|tool| find(tool, tool_dir));
        Ok(Self {
            programs: [dump?, create?, restore?, drop?],
        })
    }

    fn program(&self, tool: PgTool) -> &Path {
        let [dump, create, restore, drop] = &self.programs;
        match tool {
            PgTool::Dump => dump,
            PgTool::CreateDatabase => create,
            PgTool::Restore => restore,
            PgTool::DropDatabase => drop,
        }
    }
}

/// The tools bound to the configured database and one operation's password file.
pub(crate) struct ToolRun<'a> {
    pub(crate) tools: &'a PgTools,
    pub(crate) target: &'a PgTarget,
    pub(crate) password_file: Option<&'a PasswordFile>,
    pub(crate) owner: &'a ScratchOwner,
}

impl ToolRun<'_> {
    fn command(&self, tool: PgTool) -> Command {
        let mut command = Command::new(self.tools.program(tool));
        command
            // A missing password must fail the run, not wait on a prompt.
            .arg("--no-password")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // A timed-out tool must not keep writing after its future is dropped.
            .kill_on_drop(true)
            // The CLI reads the URL, password included, from this variable; the tool needs none
            // of it, and a child's environment is readable by the same user.
            .env_remove("DATABASE_URL");
        if let Some(password_file) = self.password_file {
            command.env("PGPASSFILE", password_file.path());
        }
        command
    }

    pub(crate) async fn dump(&self, partial: &Path) -> Result<(), PgToolError> {
        let mut command = self.command(PgTool::Dump);
        command
            .arg("--format=custom")
            .arg("--file")
            .arg(partial)
            .arg(self.target.live_dbname_arg());
        finish(PgTool::Dump, command).await
    }

    pub(crate) async fn create_scratch(
        &self,
        scratch: &ScratchDatabase,
    ) -> Result<(), PgToolError> {
        let mut command = self.command(PgTool::CreateDatabase);
        command
            // `template1` can hold objects the dump also creates, such as an extension, and
            // `pg_restore --exit-on-error` stops on the first duplicate.
            .arg("--template=template0")
            .arg(self.target.maintenance_db_arg())
            .arg(scratch.as_str());
        finish(PgTool::CreateDatabase, command).await
    }

    pub(crate) async fn restore(
        &self,
        scratch: &ScratchDatabase,
        dump_file: &Path,
    ) -> Result<(), PgToolError> {
        let mut command = self.command(PgTool::Restore);
        command
            .arg("--exit-on-error")
            .arg("--no-owner")
            .arg("--no-privileges")
            .arg(self.target.scratch_dbname_arg(scratch))
            .arg(dump_file);
        finish(PgTool::Restore, command).await
    }

    /// Drops a scratch database. The one place this crate drops a database.
    pub(crate) async fn drop_scratch(&self, scratch: &ScratchDatabase) -> Result<(), PgToolError> {
        // The name is checked here, next to the command, and not only where it is made: this
        // call destroys a database, and the configured one must never be its argument.
        let droppable_name = scratch.droppable_name(self.owner)?;
        let mut command = self.command(PgTool::DropDatabase);
        command
            .arg(self.target.maintenance_db_arg())
            .arg(droppable_name);
        finish(PgTool::DropDatabase, command).await
    }
}

async fn finish(tool: PgTool, mut command: Command) -> Result<(), PgToolError> {
    let spawn_failed = |error: std::io::Error| PgToolError::Spawn {
        tool,
        kind: error.kind(),
    };
    let mut child = command.spawn().map_err(spawn_failed)?;
    let stderr = child.stderr.take();
    let waited = tokio::time::timeout(Duration::from_millis(PG_TOOL_TIMEOUT_MS), async {
        tokio::join!(child.wait(), stderr_tail(stderr))
    })
    .await
    .map_err(|_| PgToolError::Timeout {
        tool,
        timeout_ms: PG_TOOL_TIMEOUT_MS,
    })?;
    let (status, stderr_tail) = waited;
    let status = status.map_err(|error| PgToolError::Wait {
        tool,
        kind: error.kind(),
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(PgToolError::Exit {
            tool,
            status,
            stderr_tail,
        })
    }
}

/// The last lines of a tool's stderr, at most [`STDERR_TAIL_LINES`] lines and
/// [`STDERR_TAIL_BYTES`] bytes. Memory stays bounded however much the tool writes.
async fn stderr_tail(stderr: Option<ChildStderr>) -> String {
    let Some(mut stderr) = stderr else {
        return String::new();
    };
    let mut tail: VecDeque<u8> = VecDeque::with_capacity(STDERR_TAIL_BYTES * 2);
    let mut chunk = [0_u8; STDERR_TAIL_BYTES];
    // A read error ends the tail early; the exit status still decides the outcome.
    while let Ok(read_bytes) = stderr.read(&mut chunk).await {
        if read_bytes == 0 {
            break;
        }
        tail.extend(chunk.get(..read_bytes).unwrap_or_default());
        let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
        tail.drain(..excess);
    }
    let text = String::from_utf8_lossy(tail.make_contiguous()).into_owned();
    let lines: Vec<&str> = text.lines().rev().take(STDERR_TAIL_LINES).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}
