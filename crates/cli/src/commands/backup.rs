//! `lifefs backup create --dir <folder>` and `lifefs backup verify --dir <folder> <id>`: the
//! same `lifefs-backup` calls as the server's `POST /backups` routes, run against
//! `DATABASE_URL`. The CLI has no HTTP client; like every store command it works on the
//! database directly. It waits for the operation's task and prints the run's end state. The
//! lock it takes is the server's, so a CLI run and a server run never overlap.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_backup::{BackupRun, BackupRunId, BackupRunRecord, BackupService};
use uuid::Uuid;

use crate::registry::{Context, RunCommand};

/// Where the dump files are and where the Postgres tools are.
#[derive(clap::Args)]
pub(crate) struct BackupFolders {
    /// The folder the dump files go into. Created 0700 when missing.
    #[arg(long)]
    dir: PathBuf,
    /// The folder that holds `pg_dump`, `pg_restore`, `createdb` and `dropdb`. `PATH` when
    /// unset.
    #[arg(long)]
    pg_bin_dir: Option<PathBuf>,
}

#[derive(clap::Args)]
pub(crate) struct BackupCreate {
    #[command(flatten)]
    folders: BackupFolders,
}

#[derive(clap::Args)]
pub(crate) struct BackupVerify {
    #[command(flatten)]
    folders: BackupFolders,
    /// The backup run's id, as `lifefs backup create` printed it.
    id: Uuid,
}

async fn backup_service(
    context: &Context,
    folders: &BackupFolders,
) -> anyhow::Result<BackupService> {
    let store = context.store().await?;
    let database_url = context.config.require_database()?;
    Ok(BackupService::start(
        store,
        database_url.as_str(),
        &folders.dir,
        folders.pg_bin_dir.as_deref(),
    )?)
}

impl RunCommand for BackupCreate {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let service = backup_service(context, &self.folders).await?;
        let run = service.create().await?.finish().await?;
        report(&run, std::io::stdout().lock())
    }
}

impl RunCommand for BackupVerify {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let service = backup_service(context, &self.folders).await?;
        let run = service
            .verify(BackupRunId::from_uuid(self.id))
            .await?
            .finish()
            .await?;
        report(&run, std::io::stdout().lock())
    }
}

/// `backup <id>: created`, then the file facts or the failure. Only `created` and `verified`
/// exit 0, so a script never reads an unfinished or failed run as done.
fn report(record: &BackupRunRecord, mut out: impl Write) -> anyhow::Result<ExitCode> {
    let run = &record.run;
    writeln!(out, "backup {}: {}", record.id, run.state().as_str())?;
    if let Some(path) = run.path() {
        writeln!(out, "file: {}", path.as_str())?;
    }
    if let Some(dump) = run.dump() {
        writeln!(out, "bytes: {}", dump.bytes)?;
        writeln!(out, "sha256: {}", dump.sha256.as_str())?;
    }
    if let Some(failure) = run.failure() {
        writeln!(out, "failure: {failure}")?;
    }
    Ok(match run {
        BackupRun::Created { .. } | BackupRun::Verified { .. } => ExitCode::SUCCESS,
        BackupRun::Running { .. }
        | BackupRun::Verifying { .. }
        | BackupRun::VerifyFailed { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => ExitCode::FAILURE,
    })
}
