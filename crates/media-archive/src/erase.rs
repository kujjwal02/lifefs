//! The erase of one call's media, local and archived, for a deleted meeting (decision 65). The
//! caller decides that the erase is due; this module only removes what it is pointed at, and
//! checks first that each target is a call folder.

use std::path::Path;

use lifefs_core::CallFolderName;

use crate::drive::DriveClient;
use crate::error::{ArchiveError, DriveError};
use crate::lock::ArchiveLock;

/// Where the call's archived copy is.
#[derive(Debug, Clone, Copy)]
pub enum ArchivedCopy<'a> {
    /// The call was never archived.
    NotArchived,
    /// The Drive folder the call's `media_archived` line named, with a client for its account.
    Drive {
        drive_folder_id: &'a str,
        drive: &'a DriveClient,
    },
}

/// One call's media to erase.
#[derive(Debug, Clone, Copy)]
pub struct EraseTarget<'a> {
    /// The app's calls folder, the parent of every call folder.
    pub calls_dir: &'a Path,
    /// The call folder's name, as the `media_finalized` line carried it.
    pub call_folder: &'a CallFolderName,
    pub archived: ArchivedCopy<'a>,
}

/// What happened to one copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Erased {
    Deleted,
    /// An earlier run or the owner removed it already.
    AlreadyGone,
    /// There was no copy: the call was never archived.
    NeverArchived,
}

/// What [`erase_call_media`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErasedMedia {
    pub drive: Erased,
    pub local: Erased,
}

/// Deletes the call's Drive folder with every file in it, then the local call folder with
/// everything in it: media, stems, video fragments, manifests and receipt. Drive goes first, so
/// a failed run leaves the local copy and a retry finds the Drive copy gone. A copy that is gone
/// already counts as erased, so the call can be repeated until it succeeds.
///
/// The Drive folder must sit directly in the archive's root folder, and the local folder must
/// be a real folder (no symlink) directly in `calls_dir`; anything else is
/// [`ArchiveError::NotACallFolder`] and nothing is deleted.
///
/// # Errors
/// [`ArchiveError::NotACallFolder`], [`ArchiveError::Busy`] while an archive or restore run holds
/// the folder, Drive errors, or [`ArchiveError::LocalFile`] when the folder cannot be removed.
pub async fn erase_call_media(target: EraseTarget<'_>) -> Result<ErasedMedia, ArchiveError> {
    let drive = match target.archived {
        ArchivedCopy::NotArchived => Erased::NeverArchived,
        ArchivedCopy::Drive {
            drive_folder_id,
            drive,
        } => erase_drive_folder(drive_folder_id, drive).await?,
    };
    let local = erase_local_folder(&target.calls_dir.join(target.call_folder.as_str())).await?;
    Ok(ErasedMedia { drive, local })
}

async fn erase_drive_folder(
    drive_folder_id: &str,
    drive: &DriveClient,
) -> Result<Erased, ArchiveError> {
    let Some(root) = drive.archive_root().await? else {
        // No archive root means no call folder under it either.
        return Ok(Erased::AlreadyGone);
    };
    let stored = match drive.file(drive_folder_id).await {
        Ok(stored) => stored,
        Err(DriveError::NotFound { .. }) => return Ok(Erased::AlreadyGone),
        Err(error) => return Err(error.into()),
    };
    // A wrong id must never reach the root folder or anything outside it.
    if stored.id == root || !stored.parents.contains(&root) {
        return Err(ArchiveError::NotACallFolder);
    }
    Ok(if drive.delete(&stored.id).await? {
        Erased::Deleted
    } else {
        Erased::AlreadyGone
    })
}

async fn erase_local_folder(folder: &Path) -> Result<Erased, ArchiveError> {
    let metadata = match tokio::fs::symlink_metadata(folder).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Erased::AlreadyGone);
        }
        Err(error) => return Err(ArchiveError::local_file(folder)(error)),
    };
    if !metadata.file_type().is_dir() {
        return Err(ArchiveError::NotACallFolder);
    }
    // Held until the folder is gone; the lock file goes with it.
    let _lock = ArchiveLock::take(folder)?;
    tokio::fs::remove_dir_all(folder)
        .await
        .map_err(ArchiveError::local_file(folder))?;
    Ok(Erased::Deleted)
}
