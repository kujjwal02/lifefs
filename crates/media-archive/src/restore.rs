//! Download of an archived call back into a local folder. A stem that Drive holds as FLAC is
//! decoded into the WAV the manifest names, so every reader of the folder finds the file it
//! knows; a file that Drive holds as it is, a WAV stem of an older archive included, is placed
//! as downloaded.

use std::path::{Path, PathBuf};

use lifefs_core::Sha256Hex;

use crate::checksum::{LocalStamp, local_stamp};
use crate::drive::DriveClient;
use crate::error::ArchiveError;
use crate::flac_copy::{StagedFor, decode_into, remove_staged, staged_flac_path};
use crate::lock::ArchiveLock;
use crate::receipt::{ArchiveReceipt, ArchivedFile, DriveForm};
use crate::verify::check_content;

/// A download keeps this suffix until its size and checksum are checked.
const STAGED_SUFFIX: &str = ".restoring";

/// Downloads every file of `receipt` into `into` under its relative path, and checks size and
/// SHA-256 before the file takes its final name. A stem's FLAC is checked as downloaded, then
/// decoded, and the WAV is checked against the receipt before it takes the stem's name. A file
/// that is already there with the right content is kept; one with other content stops the
/// restore and stays as it is. Staged files a killed restore left are removed first.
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
    let (folder_names, name) = file.relative_path.parts();
    let real_parent = real_folder(root, &folder_names).await?;
    let target = real_parent.join(name);
    let staged = staged_path(&target);
    let staged_flac = staged_flac_path(&target, StagedFor::Restore);
    remove_staged_file(&staged).await?;
    remove_staged_file(&staged_flac).await?;
    if tokio::fs::symlink_metadata(&target).await.is_ok() {
        return keep_matching(file, target).await;
    }
    // Checked before the download, so a copy that already differs costs no transfer.
    let stored = drive.file(&file.drive_file_id).await?;
    let (drive_bytes, drive_sha256) = file.drive_content();
    check_content(&stored, drive_bytes, drive_sha256)?;
    // `create_new` fails on an existing file or symlink, so the staged file is ours alone.
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .await
        .map_err(ArchiveError::local_file(&staged))?;
    let placed = match &file.drive_form {
        DriveForm::Original => download_and_place(file, &staged, &target, drive).await,
        DriveForm::Flac { .. } => {
            decode_and_discard_flac(file, &staged_flac, &staged, &target, drive).await
        }
    };
    // The staged name is this run's own file, never a media file; a failed run must not leave
    // a full copy behind. After a rename it is gone already.
    let discarded = remove_staged(&staged).await;
    placed?;
    discarded?;
    sync_folder(&real_parent).await
}

/// Decodes the stem's FLAC into `staged`, then removes the staged FLAC.
async fn decode_and_discard_flac(
    file: &ArchivedFile,
    staged_flac: &Path,
    staged: &Path,
    target: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    let placed = decode_and_place(file, staged_flac, staged, target, drive).await;
    let discarded = remove_staged(staged_flac).await;
    // A failed placement is the error to return, so a failed discard shows only here.
    if let (Err(_placed), Err(discard_error)) = (&placed, &discarded) {
        tracing::warn!(
            error.kind = discard_error.log_fields().error_kind,
            "the staged FLAC of a failed restore could not be removed"
        );
    }
    placed.and(discarded)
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
    check_stamp(&downloaded, file.bytes, &file.sha256, "size", "SHA-256")?;
    place(staged, target).await
}

/// Downloads the stem's FLAC into `staged_flac`, decodes it into `staged`, and gives the WAV
/// the stem's name once it has the receipt's size and SHA-256.
async fn decode_and_place(
    file: &ArchivedFile,
    staged_flac: &Path,
    staged: &Path,
    target: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    // `create_new` fails on an existing file or symlink, so the staged file is ours alone.
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged_flac)
        .await
        .map_err(ArchiveError::local_file(staged_flac))?;
    drive.download(&file.drive_file_id, staged_flac).await?;
    let downloaded = local_stamp(staged_flac).await?;
    let (drive_bytes, drive_sha256) = file.drive_content();
    check_stamp(&downloaded, drive_bytes, drive_sha256, "size", "SHA-256")?;
    let decoded = decode_into(staged_flac, staged)
        .await?
        .ok_or_else(|| download_mismatch("FLAC stream", "a stem".to_owned(), "none".to_owned()))?;
    check_stamp(
        &decoded,
        file.bytes,
        &file.sha256,
        "decoded size",
        "decoded SHA-256",
    )?;
    // The stamp above is of the bytes the decoder wrote; the file is read back too, so the check
    // covers what the disk holds.
    let written = local_stamp(staged).await?;
    check_stamp(
        &written,
        file.bytes,
        &file.sha256,
        "decoded size",
        "decoded SHA-256",
    )?;
    place(staged, target).await
}

fn check_stamp(
    actual: &LocalStamp,
    bytes: u64,
    sha256: &Sha256Hex,
    size_field: &'static str,
    sha256_field: &'static str,
) -> Result<(), ArchiveError> {
    if actual.bytes != bytes {
        return Err(download_mismatch(
            size_field,
            bytes.to_string(),
            actual.bytes.to_string(),
        ));
    }
    if actual.sha256 != *sha256 {
        return Err(download_mismatch(
            sha256_field,
            sha256.as_str().to_owned(),
            actual.sha256.as_str().to_owned(),
        ));
    }
    Ok(())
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
