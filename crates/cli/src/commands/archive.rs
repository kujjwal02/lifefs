//! `lifefs archive [<call>] [--all] [--dry-run]`: uploads a finalized call folder's media to the
//! Drive copy and saves the archive receipt in the folder, as the desktop job host's archive
//! step does. The command deletes no local file: the media purge owns that, after the server
//! confirms the copy (decisions 93 and 95). The host sends the `MediaArchived` line to the server
//! when its job next reaches the archive step and finds the receipt.
//!
//! `--dry-run` lists what each folder would do and needs no server or Drive sign-in. A folder
//! with a failed upload leaves no receipt, so the next run goes on from what Drive holds. Exits 1
//! when any folder failed.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use lifefs_core::MediaManifest;
use lifefs_media_archive::archive_call;

use crate::call_folder;
use crate::drive_grant::{DriveGrants, DrivePurpose};
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct Archive {
    /// A call folder name or a meeting id.
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    call: Option<String>,
    /// Every call folder.
    #[arg(long)]
    all: bool,
    /// Print each folder's state and the bytes it would upload. Uploads nothing.
    #[arg(long)]
    dry_run: bool,
}

/// Which call folders a run takes.
enum ArchiveTarget {
    One(String),
    All,
}

/// Whether a run uploads or only prints what it would.
#[derive(Clone, Copy)]
enum ArchiveMode {
    Upload,
    DryRun,
}

/// What one folder is ready for.
enum FolderState {
    /// No manifest: the call is not finalized.
    NotFinalized,
    /// The receipt is there: Drive holds the copy.
    Archived { file_count: usize },
    /// A manifest and no receipt.
    Ready { manifest: MediaManifest },
}

fn folder_state(folder: &Path) -> anyhow::Result<FolderState> {
    if let Some(receipt) = call_folder::receipt(folder)? {
        return Ok(FolderState::Archived {
            file_count: receipt.files.len(),
        });
    }
    Ok(match call_folder::manifest(folder)? {
        Some(manifest) => FolderState::Ready { manifest },
        None => FolderState::NotFinalized,
    })
}

impl RunCommand for Archive {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let target = match (self.call, self.all) {
            (Some(call), false) => ArchiveTarget::One(call),
            (None, true) => ArchiveTarget::All,
            (Some(_), true) | (None, false) => {
                anyhow::bail!("give either a call folder or meeting id, or --all")
            }
        };
        let mode = if self.dry_run {
            ArchiveMode::DryRun
        } else {
            ArchiveMode::Upload
        };
        let folders = match &target {
            ArchiveTarget::One(call) => vec![call_folder::resolve(context, call).await?],
            ArchiveTarget::All => call_folder::all(&context.config.calls_dir)?,
        };
        let grants = match mode {
            ArchiveMode::DryRun => None,
            ArchiveMode::Upload => Some(DriveGrants::connect(
                &context.config,
                DrivePurpose::NewUpload,
            )?),
        };
        let mut out = std::io::stdout().lock();
        let mut failed_count = 0_usize;
        let mut ready_count = 0_usize;
        for folder in &folders {
            let name = call_folder::name_of(folder);
            let (line, outcome) = match report_folder(folder, grants.as_ref()).await {
                Ok(done) => done,
                Err(error) => (format!("failed  {error}"), FolderOutcome::Failed),
            };
            writeln!(out, "{name}  {line}")?;
            match outcome {
                FolderOutcome::Skipped => {}
                FolderOutcome::Ready => ready_count += 1,
                FolderOutcome::Failed => failed_count += 1,
            }
        }
        if folders.len() > 1 {
            writeln!(
                out,
                "{ready_count} of {} call folders were ready, {failed_count} failed",
                folders.len()
            )?;
        }
        Ok(if failed_count == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}

/// How one folder counts in the closing line.
enum FolderOutcome {
    /// Held or already archived.
    Skipped,
    /// Ready, and uploaded unless this is a dry run.
    Ready,
    Failed,
}

/// The line for one folder, and how it counts. `grants` is `None` on a dry run.
async fn report_folder(
    folder: &Path,
    grants: Option<&DriveGrants>,
) -> anyhow::Result<(String, FolderOutcome)> {
    let manifest = match folder_state(folder)? {
        FolderState::NotFinalized => {
            return Ok(("held  not finalized".to_owned(), FolderOutcome::Skipped));
        }
        FolderState::Archived { file_count } => {
            return Ok((
                format!("archived  {file_count} files at Drive"),
                FolderOutcome::Skipped,
            ));
        }
        FolderState::Ready { manifest } => manifest,
    };
    let file_count = manifest.files.len();
    let size = describe_bytes(manifest.files.iter().map(|file| file.bytes).sum());
    let Some(grants) = grants else {
        return Ok((
            format!("ready  uploads {file_count} files, {size}"),
            FolderOutcome::Ready,
        ));
    };
    Ok(match upload_folder(grants, folder, &manifest).await {
        Ok(()) => (
            format!("archived  {file_count} files, {size} uploaded"),
            FolderOutcome::Ready,
        ),
        Err(error) => (
            format!("failed  {error}; the next run goes on from what Drive holds"),
            FolderOutcome::Failed,
        ),
    })
}

async fn upload_folder(
    grants: &DriveGrants,
    folder: &Path,
    manifest: &MediaManifest,
) -> anyhow::Result<()> {
    // One client per folder: a run of hours would outlive one token, and each folder asks the
    // server for the keeper of now.
    let drive = grants.drive().await?;
    let receipt = archive_call(folder, manifest, &drive).await?;
    call_folder::save_receipt(folder, &receipt)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a size shown to one decimal of a megabyte"
)]
fn describe_bytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}
