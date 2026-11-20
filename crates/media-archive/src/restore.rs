//! Download of an archived call back into a local folder.

use std::path::{Path, PathBuf};

use crate::archive::{local_path, path_parts};
use crate::checksum::local_stamp;
use crate::drive::DriveClient;
use crate::error::{ArchiveError, DriveError};
use crate::receipt::{ArchiveReceipt, ArchivedFile};

/// A download keeps this suffix until its size and checksum are checked.
const STAGED_SUFFIX: &str = "restoring";

/// Downloads every file of `receipt` into `into` under its relative path, and checks size and
/// SHA-256 before the file takes its final name. A file that is already there with the right
/// content is kept; one with other content stops the restore and stays as it is.
///
/// # Errors
/// [`ArchiveError`] when Drive no longer holds a file, a download differs from the receipt, or a
/// local file cannot be written.
pub async fn restore_call(
    receipt: &ArchiveReceipt,
    into: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    for file in &receipt.files {
        restore_file(file, into, drive).await?;
    }
    Ok(())
}

async fn restore_file(
    file: &ArchivedFile,
    into: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    let parts = path_parts(&file.relative_path)?;
    let target = local_path(into, &parts);
    if is_present(&target).await? {
        return keep_matching(file, target).await;
    }
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(ArchiveError::local_file(parent))?;
    }
    let stored = drive.file(&file.drive_file_id).await?;
    if stored.is_trashed {
        return Err(DriveError::Trashed { file_id: stored.id }.into());
    }
    let staged = staged_path(&target);
    // `create_new` fails on an existing file or symlink, so the staged file is ours alone.
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .await
        .map_err(ArchiveError::local_file(&staged))?;
    let placed = download_and_place(file, &staged, &target, drive).await;
    // The staged name is this run's own file, never a media file; a failed run must not leave
    // a full copy behind.
    let discarded = tokio::fs::remove_file(&staged)
        .await
        .map_err(ArchiveError::local_file(&staged));
    placed.and(discarded)
}

async fn download_and_place(
    file: &ArchivedFile,
    staged: &Path,
    target: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    drive
        .download(&file.drive_file_id, staged, file.bytes)
        .await?;
    // The check reads the file back, so it covers what the disk holds, not what the socket sent.
    let downloaded = local_stamp(staged).await?;
    if downloaded.bytes != file.bytes {
        return Err(download_mismatch(
            file,
            "size",
            file.bytes.to_string(),
            downloaded.bytes.to_string(),
        ));
    }
    if downloaded.sha256 != file.sha256 {
        return Err(download_mismatch(
            file,
            "SHA-256",
            file.sha256.clone(),
            downloaded.sha256,
        ));
    }
    // A hard link fails when the target exists, where a rename would replace it. A file that
    // appeared during the download is not ours to replace.
    tokio::fs::hard_link(staged, target)
        .await
        .map_err(|source| {
            // Only an existing target means "differs"; every other kind is an I/O failure,
            // including kinds std adds later.
            if source.kind() == std::io::ErrorKind::AlreadyExists {
                ArchiveError::LocalFileDiffers {
                    path: target.to_owned(),
                }
            } else {
                ArchiveError::LocalFile {
                    path: target.to_owned(),
                    source,
                }
            }
        })
}

async fn keep_matching(file: &ArchivedFile, target: PathBuf) -> Result<(), ArchiveError> {
    let local = local_stamp(&target).await?;
    if local.bytes == file.bytes && local.sha256 == file.sha256 {
        Ok(())
    } else {
        Err(ArchiveError::LocalFileDiffers { path: target })
    }
}

async fn is_present(path: &Path) -> Result<bool, ArchiveError> {
    tokio::fs::try_exists(path)
        .await
        .map_err(ArchiveError::local_file(path))
}

fn staged_path(target: &Path) -> PathBuf {
    // The process id and the clock make the name unique for each run, so two restores never
    // share one staged file.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_nanos());
    let mut name = target.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}-{nanos}.{STAGED_SUFFIX}", std::process::id()));
    target.with_file_name(name)
}

fn download_mismatch(
    file: &ArchivedFile,
    field: &'static str,
    expected: String,
    actual: String,
) -> ArchiveError {
    ArchiveError::VerificationFailed {
        relative_path: file.relative_path.clone(),
        field,
        expected,
        actual,
    }
}
