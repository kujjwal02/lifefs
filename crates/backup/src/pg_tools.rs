//! The Postgres client tools this crate runs: `pg_dump`, `createdb`, `pg_restore`, `dropdb`.
//! Each runs with an argument list, never a shell string. The password goes through the
//! `PGPASSWORD` environment variable, so it is in no argument list and in no error text.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use percent_encoding::percent_decode_str;
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions as _, Connection as _};
use tokio::process::Command;
use url::Url;

use crate::scratch::{DropRefused, SCRATCH_PREFIX, ScratchDatabase};

const DEFAULT_POSTGRES_PORT: u16 = 5432;
/// A dump or restore of the whole store; a tool still running after this is stuck.
const PG_TOOL_TIMEOUT_MS: u64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PgTool {
    Dump,
    CreateDatabase,
    Restore,
    DropDatabase,
}

impl PgTool {
    const fn program(self) -> &'static str {
        match self {
            Self::Dump => "pg_dump",
            Self::CreateDatabase => "createdb",
            Self::Restore => "pg_restore",
            Self::DropDatabase => "dropdb",
        }
    }
}

/// Why the configured database URL cannot be used. Never holds the URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DatabaseUrlError {
    #[error("database_url is not a URL")]
    NotUrl,
    #[error("database_url must have a host")]
    NoHost,
    #[error("database_url must have a user")]
    NoUser,
    #[error("database_url must name a database in its path")]
    NoDatabase,
    #[error("database_url user, password or database is not valid percent-encoded UTF-8")]
    NotUtf8,
    #[error("database_url must not name a database that starts with the scratch prefix")]
    ScratchPrefix,
}

/// A failed tool run. The text holds the tool name and its exit, never its output: `pg_restore`
/// messages can quote stored rows.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PgToolError {
    #[error("{} could not start: {kind:?}", .tool.program())]
    Spawn {
        tool: PgTool,
        kind: std::io::ErrorKind,
    },
    #[error("{} ended with {status}", .tool.program())]
    Exit { tool: PgTool, status: ExitStatus },
    #[error("{} ran longer than {timeout_ms} ms", .tool.program())]
    Timeout { tool: PgTool, timeout_ms: u64 },
    #[error("the scratch database was not dropped: {0}")]
    DropRefused(#[from] DropRefused),
    #[error("the restored database could not be read")]
    RestoredUnreadable,
}

/// Where the tools connect: the parts of the configured database URL.
#[derive(Clone)]
pub(crate) struct PgTarget {
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    database: String,
}

fn decoded(text: &str) -> Result<String, DatabaseUrlError> {
    percent_decode_str(text)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| DatabaseUrlError::NotUtf8)
}

impl PgTarget {
    pub(crate) fn parse(database_url: &str) -> Result<Self, DatabaseUrlError> {
        let url = Url::parse(database_url).map_err(|_| DatabaseUrlError::NotUrl)?;
        let host = url.host_str().ok_or(DatabaseUrlError::NoHost)?.to_owned();
        let user = decoded(url.username())?;
        if user.is_empty() {
            return Err(DatabaseUrlError::NoUser);
        }
        let database = decoded(url.path().trim_start_matches('/'))?;
        if database.is_empty() {
            return Err(DatabaseUrlError::NoDatabase);
        }
        // A live database with a scratch-like name would sit one check away from `dropdb`.
        if database.starts_with(SCRATCH_PREFIX) {
            return Err(DatabaseUrlError::ScratchPrefix);
        }
        let password = url.password().map(decoded).transpose()?;
        Ok(Self {
            host,
            port: url.port().unwrap_or(DEFAULT_POSTGRES_PORT),
            user,
            password,
            database,
        })
    }

    fn command(&self, tool: PgTool) -> Command {
        let mut command = Command::new(tool.program());
        command
            .arg("--host")
            .arg(&self.host)
            .arg("--port")
            .arg(self.port.to_string())
            .arg("--username")
            .arg(&self.user)
            // A missing password must fail the run, not wait on a prompt.
            .arg("--no-password")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // A timed-out tool must not keep writing after its future is dropped.
            .kill_on_drop(true);
        if let Some(password) = &self.password {
            command.env("PGPASSWORD", password);
        }
        command
    }

    pub(crate) async fn dump(&self, dump_file: &Path) -> Result<(), PgToolError> {
        let mut command = self.command(PgTool::Dump);
        command
            .arg("--format=custom")
            .arg("--file")
            .arg(dump_file)
            .arg("--dbname")
            .arg(&self.database);
        finish(PgTool::Dump, command).await
    }

    pub(crate) async fn create_scratch(
        &self,
        scratch: &ScratchDatabase,
    ) -> Result<(), PgToolError> {
        let mut command = self.command(PgTool::CreateDatabase);
        command.arg(scratch.as_str());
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
            .arg("--dbname")
            .arg(scratch.as_str())
            .arg(dump_file);
        finish(PgTool::Restore, command).await
    }

    /// Drops a scratch database. The one place this crate drops a database.
    pub(crate) async fn drop_scratch(&self, scratch: &ScratchDatabase) -> Result<(), PgToolError> {
        // The name is checked here, next to the command, and not only where it is made: this
        // call destroys a database, and the configured one must never be its argument.
        let droppable_name = scratch.droppable_name(&self.database)?;
        let mut command = self.command(PgTool::DropDatabase);
        command.arg(droppable_name);
        finish(PgTool::DropDatabase, command).await
    }

    /// How many tables the restored scratch database holds in `public`.
    pub(crate) async fn public_table_count(
        &self,
        scratch: &ScratchDatabase,
    ) -> Result<i64, PgToolError> {
        let mut options = PgConnectOptions::new()
            .host(&self.host)
            .port(self.port)
            .username(&self.user)
            .database(scratch.as_str());
        if let Some(password) = &self.password {
            options = options.password(password);
        }
        let mut connection = options
            .connect()
            .await
            .map_err(|_| PgToolError::RestoredUnreadable)?;
        let counted = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'public'",
        )
        .fetch_one(&mut connection)
        .await;
        // `dropdb` refuses a database that still has a session, so the close comes first.
        let closed = connection.close().await;
        let table_count = counted.map_err(|_| PgToolError::RestoredUnreadable)?;
        closed.map_err(|_| PgToolError::RestoredUnreadable)?;
        Ok(table_count)
    }
}

async fn finish(tool: PgTool, mut command: Command) -> Result<(), PgToolError> {
    let waited = tokio::time::timeout(Duration::from_millis(PG_TOOL_TIMEOUT_MS), command.status())
        .await
        .map_err(|_| PgToolError::Timeout {
            tool,
            timeout_ms: PG_TOOL_TIMEOUT_MS,
        })?;
    let status = waited.map_err(|error| PgToolError::Spawn {
        tool,
        kind: error.kind(),
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(PgToolError::Exit { tool, status })
    }
}
