//! Download of an archived call back into a local folder.

use std::path::{Path, PathBuf};

use crate::checksum::local_stamp;
use crate::drive::DriveClient;
use crate::error::ArchiveError;
use crate::lock::ArchiveLock;
use crate::receipt::{ArchiveReceipt, ArchivedFile};
use crate::verify::check_content;

/// A download keeps this suffix until its size and checksum are checked.
const STAGED_SUFFIX: &str = ".restoring";

/// Downloads every file of `receipt` into `into` under its relative path, and checks size and
/// SHA-256 before the file takes its final name. A file that is already there with the right
/// content is kept; one with other content stops the restore and stays as it is. Staged files a
/// killed restore left are removed first.
///
/// # Errors
/// [`ArchiveError`] when another run holds the folder (`Busy`), Drive no longer holds a file or
/// holds it with other content, a download differs from the receipt, a path leaves `into`, or a
/// local file cannot be written.
pub async fn restore_call(
    receipt: &ArchiveReceipt,
    into: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    tokio::fs::create_dir_all(into)
        .await
        .map_err(ArchiveError::local_file(into))?;
    let _lock = ArchiveLock::take(into)?;
    let root = tokio::fs::canonicalize(into)
        .await
        .map_err(ArchiveError::local_file(into))?;
    for file in &receipt.files {
        restore_file(file, &root, drive).await?;
    }
    Ok(())
}

async fn restore_file(
    file: &ArchivedFile,
    root: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    // MediaPath refused empty, `.` and `..` parts, so no part leaves `root`.
    let parts: Vec<&str> = file.relative_path.as_str().split('/').collect();
    let Some((name, folder_names)) = parts.split_last() else {
        return Err(ArchiveError::PathOutsideFolder);
    };
    let real_parent = real_folder(root, folder_names).await?;
    let target = real_parent.join(name);
    let staged = staged_path(&target);
    remove_staged_file(&staged).await?;
    if tokio::fs::symlink_metadata(&target).await.is_ok() {
        return keep_matching(file, target).await;
    }
    // Checked before the download, so a copy that already differs costs no transfer.
    let stored = drive.file(&file.drive_file_id).await?;
    check_content(&stored, file.bytes, &file.sha256)?;
    // `create_new` fails on an existing file or symlink, so the staged file is ours alone.
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .await
        .map_err(ArchiveError::local_file(&staged))?;
    let placed = download_and_place(file, &staged, &target, drive).await;
    // The staged name is this run's own file, never a media file; a failed run must not leave
    // a full copy behind. After a rename it is gone already.
    let discarded = match tokio::fs::remove_file(&staged).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(ArchiveError::local_file(&staged)(error))
        }
        Ok(()) | Err(_) => Ok(()),
    };
    placed?;
    discarded?;
    sync_folder(&real_parent).await
}

async fn download_and_place(
    file: &ArchivedFile,
    staged: &Path,
    target: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    drive.download(&file.drive_file_id, staged).await?;
    // The check reads the file back, so it covers what the disk holds, not what the socket sent.
    let downloaded = local_stamp(staged).await?;
    if downloaded.bytes != file.bytes {
        return Err(download_mismatch(
            "size",
            file.bytes.to_string(),
            downloaded.bytes.to_string(),
        ));
    }
    if downloaded.sha256 != file.sha256 {
        return Err(download_mismatch(
            "SHA-256",
            file.sha256.as_str().to_owned(),
            downloaded.sha256.as_str().to_owned(),
        ));
    }
    place(staged, target).await
}

/// Gives the staged file its final name without replacing a file that appeared meanwhile. A
/// hard link fails when the target exists, where a rename would replace it. A volume with no
/// hard links (exFAT) gets a rename after a check that the target is absent: the folder's
/// `archive.lock` keeps other restores out, and no other lifefs writer touches a restored path.
async fn place(staged: &Path, target: &Path) -> Result<(), ArchiveError> {
    let link_error = match tokio::fs::hard_link(staged, target).await {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let kind = link_error.kind();
    if kind == std::io::ErrorKind::AlreadyExists {
        return Err(ArchiveError::LocalFileDiffers {
            path: target.to_owned(),
        });
    }
    let has_no_hard_links = matches!(
        kind,
        std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
    );
    // Every other kind is an I/O failure, including kinds std adds later.
    if !has_no_hard_links {
        return Err(ArchiveError::local_file(target)(link_error));
    }
    if tokio::fs::symlink_metadata(target).await.is_ok() {
        return Err(ArchiveError::LocalFileDiffers {
            path: target.to_owned(),
        });
    }
    tokio::fs::rename(staged, target)
        .await
        .map_err(ArchiveError::local_file(target))
}

/// A restored name is durable only once its folder is synced: a power loss before that can drop
/// a file the caller already recorded as restored.
async fn sync_folder(folder: &Path) -> Result<(), ArchiveError> {
    let handle = tokio::fs::File::open(folder)
        .await
        .map_err(ArchiveError::local_file(folder))?;
    handle
        .sync_all()
        .await
        .map_err(ArchiveError::local_file(folder))
}

/// The folder `folder_names` under `root`, each part checked before it is created, so a
/// symlinked part never leads a create or a write out of `root`. The folder lock is held, so no
/// other lifefs run swaps a part meanwhile.
async fn real_folder(root: &Path, folder_names: &[&str]) -> Result<PathBuf, ArchiveError> {
    let mut folder = root.to_path_buf();
    for name in folder_names {
        folder.push(name);
        match tokio::fs::symlink_metadata(&folder).await {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => return Err(ArchiveError::PathOutsideFolder),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tokio::fs::create_dir(&folder)
                    .await
                    .map_err(ArchiveError::local_file(&folder))?;
            }
            Err(error) => return Err(ArchiveError::local_file(&folder)(error)),
        }
    }
    Ok(folder)
}

/// Removes the staged file a killed restore left for this target. Only this receipt file's
/// staged name is touched, so no file lifefs did not make is removed.
async fn remove_staged_file(staged: &Path) -> Result<(), ArchiveError> {
    let is_file = tokio::fs::symlink_metadata(staged)
        .await
        .is_ok_and(|metadata| metadata.file_type().is_file());
    if !is_file {
        return Ok(());
    }
    tokio::fs::remove_file(staged)
        .await
        .map_err(ArchiveError::local_file(staged))
}

async fn keep_matching(file: &ArchivedFile, target: PathBuf) -> Result<(), ArchiveError> {
    let is_file = tokio::fs::symlink_metadata(&target)
        .await
        .is_ok_and(|metadata| metadata.file_type().is_file());
    if !is_file {
        return Err(ArchiveError::LocalFileDiffers { path: target });
    }
    let local = local_stamp(&target).await?;
    if local.bytes == file.bytes && local.sha256 == file.sha256 {
        Ok(())
    } else {
        Err(ArchiveError::LocalFileDiffers { path: target })
    }
}

fn staged_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_owned();
    name.push(STAGED_SUFFIX);
    target.with_file_name(name)
}

fn download_mismatch(field: &'static str, expected: String, actual: String) -> ArchiveError {
    ArchiveError::VerificationFailed {
        field,
        expected,
        actual,
    }
}
