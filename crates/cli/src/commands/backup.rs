//! `lifefs backup create --dir <folder>` and `lifefs backup verify <id>`: the same
//! `lifefs-backup` calls as the server's `POST /backups` routes, run against `DATABASE_URL`.
//! The CLI has no HTTP client; like every store command it works on the database directly.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use lifefs_backup::{BackupRun, BackupRunRecord, BackupService};
use uuid::Uuid;

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct BackupCreate {
    /// The folder the dump file goes into. Created when missing.
    #[arg(long)]
    dir: PathBuf,
}

#[derive(clap::Args)]
pub(crate) struct BackupVerify {
    /// The backup run's id, as `lifefs backup create` printed it.
    id: Uuid,
}

async fn backup_service(context: &Context) -> anyhow::Result<BackupService> {
    let store = context.store().await?;
    let database_url = context.config.require_database()?;
    Ok(BackupService::new(store, database_url.as_str())?)
}

impl RunCommand for BackupCreate {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let run = backup_service(context).await?.create(&self.dir).await?;
        report(&run, std::io::stdout().lock())
    }
}

impl RunCommand for BackupVerify {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let run = backup_service(context).await?.verify(self.id).await?;
        report(&run, std::io::stdout().lock())
    }
}

/// `backup <id>: created`, then the file facts or the failure. A failed run exits 1.
fn report(run: &BackupRunRecord, mut out: impl Write) -> anyhow::Result<ExitCode> {
    writeln!(out, "backup {}: {}", run.id, run.state.as_str())?;
    if let Some(file_path) = &run.file_path {
        writeln!(out, "file: {file_path}")?;
    }
    if let (Some(bytes), Some(sha256)) = (run.bytes, &run.sha256) {
        writeln!(out, "bytes: {bytes}")?;
        writeln!(out, "sha256: {sha256}")?;
    }
    if let Some(failure) = &run.failure {
        writeln!(out, "failure: {failure}")?;
    }
    Ok(match run.state {
        BackupRun::Running | BackupRun::Created | BackupRun::Verifying | BackupRun::Verified => {
            ExitCode::SUCCESS
        }
        BackupRun::Failed => ExitCode::FAILURE,
    })
}
