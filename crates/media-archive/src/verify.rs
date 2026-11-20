//! What Drive holds of an archived call: the check behind every receipt, and a receipt built
//! again from the Drive folder alone.

use std::collections::BTreeMap;

use lifefs_core::{DriveFileId, MediaManifest, MediaPath, Sha256Hex};

use crate::archive::require_call_media;
use crate::drive::DriveClient;
use crate::drive_files::RemoteFile;
use crate::error::{ArchiveError, DriveError};
use crate::receipt::{ArchiveReceipt, ArchivedFile};

/// Checks that Drive holds every file of `manifest` now: the receipt names each with the
/// manifest's size and SHA-256, and Drive holds the named file in its folder under the receipt's
/// Drive folder, not in the trash, with that size and SHA-256. Each folder is listed once. A
/// caller runs this before it deletes a local copy, so the delete rests on what Drive holds
/// today, not on the day of the archive.
///
/// # Errors
/// [`ArchiveError::NoCallMedia`] for a manifest with no call video and no mixed audio,
/// [`ArchiveError::ReceiptIncomplete`] when the receipt misses a manifest file,
/// [`DriveError::NotFound`] when a file or folder is gone, moved or in the trash,
/// [`ArchiveError::VerificationFailed`] when a file differs, and Drive errors.
pub async fn verify_call(
    manifest: &MediaManifest,
    receipt: &ArchiveReceipt,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    require_call_media(manifest)?;
    let mut listing = FolderListing::new(&receipt.drive_folder_id);
    for wanted in &manifest.files {
        let file = receipt
            .files
            .iter()
            .find(|file| {
                file.relative_path == wanted.relative_path
                    && file.bytes == wanted.bytes
                    && file.sha256 == wanted.sha256
            })
            .ok_or(ArchiveError::ReceiptIncomplete)?;
        let (name, held) = listing.files_beside(&file.relative_path, drive).await?;
        let stored = held
            .iter()
            .find(|stored| stored.id == file.drive_file_id && stored.name == name)
            .ok_or(DriveError::NotFound {
                what: "an archived file in its call folder",
            })?;
        check_content(stored, file.bytes, &file.sha256)?;
    }
    Ok(())
}

/// Builds the receipt of `manifest` again from the Drive folder `drive_folder_id`, as the
/// `media_archived` line named it, for a call whose stored receipt is lost. Each manifest file
/// must be in the folder with the manifest's size and SHA-256; the oldest such copy is taken.
///
/// # Errors
/// [`ArchiveError::NoCallMedia`] for a manifest with no call video and no mixed audio,
/// [`DriveError::NotFound`] when Drive holds no matching copy of a manifest file, and Drive
/// errors.
pub async fn rebuild_receipt(
    drive_folder_id: &DriveFileId,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    require_call_media(manifest)?;
    let mut listing = FolderListing::new(drive_folder_id);
    let mut files = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        let (name, held) = listing.files_beside(&file.relative_path, drive).await?;
        let stored = held
            .iter()
            .find(|stored| stored.name == name && stored.has_content(file.bytes, &file.sha256))
            .ok_or(DriveError::NotFound {
                what: "a copy of a manifest file in the call's Drive folder",
            })?;
        files.push(ArchivedFile {
            relative_path: file.relative_path.clone(),
            drive_file_id: stored.id.clone(),
            bytes: file.bytes,
            sha256: file.sha256.clone(),
        });
    }
    Ok(ArchiveReceipt {
        drive_folder_id: drive_folder_id.clone(),
        files,
    })
}

/// The size and checksum check of one stored file.
pub(crate) fn check_content(
    stored: &RemoteFile,
    bytes: u64,
    sha256: &Sha256Hex,
) -> Result<(), ArchiveError> {
    if stored.is_trashed {
        return Err(DriveError::Trashed.into());
    }
    if stored.size_bytes != Some(bytes) {
        return Err(ArchiveError::VerificationFailed {
            field: "size",
            expected: bytes.to_string(),
            actual: stored
                .size_bytes
                .map_or_else(|| "none".to_owned(), |size| size.to_string()),
        });
    }
    if stored.sha256.as_ref() != Some(sha256) {
        return Err(ArchiveError::VerificationFailed {
            field: "SHA-256",
            expected: sha256.as_str().to_owned(),
            actual: stored
                .sha256
                .as_ref()
                .map_or_else(|| "none".to_owned(), |actual| actual.as_str().to_owned()),
        });
    }
    Ok(())
}

/// The files of each Drive folder under one call's folder, each listed once.
pub(crate) struct FolderListing {
    call_folder_id: DriveFileId,
    folders: BTreeMap<Vec<String>, DriveFileId>,
    files: BTreeMap<DriveFileId, Vec<RemoteFile>>,
}

impl FolderListing {
    pub(crate) fn new(call_folder_id: &DriveFileId) -> Self {
        Self {
            call_folder_id: call_folder_id.clone(),
            folders: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }

    /// The file name of `relative_path` and every file Drive holds in its folder.
    pub(crate) async fn files_beside<'path>(
        &mut self,
        relative_path: &'path MediaPath,
        drive: &DriveClient,
    ) -> Result<(&'path str, &[RemoteFile]), ArchiveError> {
        // MediaPath refused empty, `.` and `..` parts, so no part leaves the call folder.
        let parts: Vec<&str> = relative_path.as_str().split('/').collect();
        let Some((name, folder_names)) = parts.split_last() else {
            return Err(ArchiveError::PathOutsideFolder);
        };
        let parent = self.folder_id(folder_names, drive).await?;
        if !self.files.contains_key(&parent) {
            let held = drive.children(&parent).await?;
            self.files.insert(parent.clone(), held);
        }
        Ok((name, self.files.get(&parent).map_or(&[], Vec::as_slice)))
    }

    /// The Drive id of the folder `folder_names` under the call folder. Nothing is created.
    async fn folder_id(
        &mut self,
        folder_names: &[&str],
        drive: &DriveClient,
    ) -> Result<DriveFileId, ArchiveError> {
        let key: Vec<String> = folder_names.iter().map(|&name| name.to_owned()).collect();
        if let Some(known) = self.folders.get(&key) {
            return Ok(known.clone());
        }
        let mut parent = self.call_folder_id.clone();
        for name in folder_names {
            parent = drive
                .folder(name, &parent)
                .await?
                .ok_or(DriveError::NotFound {
                    what: "a folder of the call's Drive folder",
                })?;
        }
        self.folders.insert(key, parent.clone());
        Ok(parent)
    }
}
