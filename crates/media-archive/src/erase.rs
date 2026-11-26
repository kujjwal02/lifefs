//! The erase of one call's media, local and archived, for a deleted meeting (decision 65). The
//! caller decides that the erase is due; this module only removes what it is pointed at, and
//! checks first that each target is a call folder.

use std::path::Path;

use lifefs_core::{CallFolderName, DriveFileId, GoogleEmail};

use crate::drive::DriveClient;
use crate::error::{ArchiveError, DriveError};
use crate::lock::ArchiveLock;

/// Where the call's archived copy is.
#[derive(Debug, Clone, Copy)]
pub enum ArchivedCopy<'a> {
    /// The call was never archived.
    NotArchived,
    /// The Drive folder the call's `media_archived` line named, with a client. `holder` is the
    /// account the record names; `None` when unknown, and the client is then the keeper's.
    Drive {
        drive_folder_id: &'a DriveFileId,
        holder: Option<&'a GoogleEmail>,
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
/// everything in it: media, stems, video fragments, manifests and receipt. The folder lock is
/// held across both deletes, so no archive run can make a new Drive copy between them. With no
/// local folder, the erase makes an empty one to hold the lock and removes it at the end. Drive
/// goes first, so a failed run leaves the local copy and a retry finds the Drive copy gone. A copy
/// that is gone already counts as erased, so the call can be repeated until it succeeds. A Drive
/// folder missing from the client's Drive counts as gone only when the client's account is the
/// one that holds the copy: another account's Drive never shows it.
///
/// The Drive folder must be a folder named for the call, directly in the archive's root folder.
/// A folder in the trash still counts: the erase removes it for good. The local folder must be a
/// real folder (no symlink) directly in `calls_dir`. Anything else is
/// [`ArchiveError::NotACallFolder`] and nothing is deleted.
///
/// # Errors
/// [`ArchiveError::NotACallFolder`], [`ArchiveError::HolderUnknown`] for a missing Drive folder
/// whose account is unknown or another, [`ArchiveError::Busy`] while an archive or restore run holds
/// the folder, Drive errors, or [`ArchiveError::LocalFile`] when `calls_dir` is missing or the
/// folder cannot be removed.
pub async fn erase_call_media(target: EraseTarget<'_>) -> Result<ErasedMedia, ArchiveError> {
    // A missing calls folder, such as an unmounted volume, must not read as an erased copy.
    let calls_dir = tokio::fs::metadata(target.calls_dir)
        .await
        .map_err(ArchiveError::local_file(target.calls_dir))?;
    if !calls_dir.is_dir() {
        return Err(ArchiveError::NotACallFolder);
    }
    let folder = target.calls_dir.join(target.call_folder.as_str());
    let local = match tokio::fs::symlink_metadata(&folder).await {
        Ok(metadata) if metadata.file_type().is_dir() => Erased::Deleted,
        Ok(_) => return Err(ArchiveError::NotACallFolder),
        // An empty folder carries the lock, so no restore brings files back while Drive is
        // erased. A run that fails after this leaves the empty folder; the retry removes it.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tokio::fs::create_dir(&folder)
                .await
                .map_err(ArchiveError::local_file(&folder))?;
            Erased::AlreadyGone
        }
        Err(error) => return Err(ArchiveError::local_file(&folder)(error)),
    };
    // The lock file goes with the folder; the guard is dropped after the remove.
    let _lock = ArchiveLock::take(&folder)?;
    let drive = match target.archived {
        ArchivedCopy::NotArchived => Erased::NeverArchived,
        ArchivedCopy::Drive {
            drive_folder_id,
            holder,
            drive,
        } => {
            let is_holder = holder.is_some_and(|holder| holder == drive.account());
            erase_drive_folder(drive_folder_id, target.call_folder, drive, is_holder).await?
        }
    };
    tokio::fs::remove_dir_all(&folder)
        .await
        .map_err(ArchiveError::local_file(&folder))?;
    Ok(ErasedMedia { drive, local })
}

async fn erase_drive_folder(
    drive_folder_id: &DriveFileId,
    call_folder: &CallFolderName,
    drive: &DriveClient,
    is_holder: bool,
) -> Result<Erased, ArchiveError> {
    // With no root folder, nothing proves that the id is a call folder of this archive. The root
    // is looked up first: a grant that cannot see the root, such as one of another OAuth client,
    // also gets 404 for the call folder, and that must not read as an erased copy.
    let Some(root) = drive.archive_root().await? else {
        return Err(ArchiveError::NotACallFolder);
    };
    let stored = match drive.file(drive_folder_id).await {
        Ok(stored) => stored,
        Err(DriveError::NotFound { .. }) if is_holder => return Ok(Erased::AlreadyGone),
        Err(DriveError::NotFound { .. }) => return Err(ArchiveError::HolderUnknown),
        Err(error) => return Err(error.into()),
    };
    // A wrong id must never reach the root folder, anything outside it, or another call's folder.
    let is_this_call_folder = stored.is_folder
        && stored.id != root
        && stored.parents.contains(&root)
        && stored.name == call_folder.as_str();
    if !is_this_call_folder {
        return Err(ArchiveError::NotACallFolder);
    }
    Ok(if drive.delete(&stored.id).await? {
        Erased::Deleted
    } else {
        Erased::AlreadyGone
    })
}
