//! What Drive holds of an archived call: the check behind every receipt, and a receipt built
//! again from the Drive folder.
//!
//! A stem sent as FLAC is checked by the FLAC's size and SHA-256 in the receipt. The archive
//! run wrote those only after it decoded that FLAC to the manifest's bytes, so they stand for
//! the stem. With no receipt, nothing ties a FLAC at Drive to the stem, so the rebuild
//! downloads it and decodes it.

use std::collections::BTreeMap;
use std::path::Path;

use lifefs_core::{DriveFileId, MediaFile, MediaManifest, MediaPath, Sha256Hex};

use crate::archive::{local_path, require_call_media};
use crate::checksum::local_stamp;
use crate::drive::DriveClient;
use crate::drive_files::RemoteFile;
use crate::error::{ArchiveError, DriveError};
use crate::flac_copy::{
    StagedFor, decoded_stamp, flac_name, is_flac_candidate, remove_staged, staged_flac_path,
};
use crate::receipt::{ArchiveReceipt, ArchivedFile, DriveForm};

/// Checks that Drive holds every file of `manifest` now: the receipt names each with the
/// manifest's size and SHA-256, and Drive holds the named file in its folder under the receipt's
/// Drive folder, not in the trash, with the size and SHA-256 the receipt gives for its Drive
/// form: the manifest's own, or those of the stem's FLAC. Each folder is listed once. A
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
        let (_, held) = listing.files_beside(&file.relative_path, drive).await?;
        let drive_name = file.drive_name();
        let stored = held
            .iter()
            .find(|stored| stored.id == file.drive_file_id && stored.name == drive_name)
            .ok_or(DriveError::NotFound {
                what: "an archived file in its call folder",
            })?;
        let (bytes, sha256) = file.drive_content();
        check_content(stored, bytes, sha256)?;
    }
    Ok(())
}

/// Builds the receipt of `manifest` again from the Drive folder `drive_folder_id`, as the
/// `media_archived` line named it, for a call whose stored receipt is lost. Each manifest file
/// must be in the folder with the manifest's size and SHA-256; the oldest such copy is taken.
/// A stem may be there as FLAC instead: each FLAC of its name is downloaded into a staged file
/// in `folder` and decoded, and the oldest that decodes to the manifest's size and SHA-256 is
/// taken. The staged file is gone when this returns.
///
/// # Errors
/// [`ArchiveError::NoCallMedia`] for a manifest with no call video and no mixed audio,
/// [`DriveError::NotFound`] when Drive holds no matching copy of a manifest file,
/// [`ArchiveError::LocalFile`] when the staged file fails, and Drive errors.
pub async fn rebuild_receipt(
    folder: &Path,
    drive_folder_id: &DriveFileId,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    require_call_media(manifest)?;
    let mut listing = FolderListing::new(drive_folder_id);
    let mut files = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        let (name, held) = listing.files_beside(&file.relative_path, drive).await?;
        let original = held
            .iter()
            .find(|stored| stored.name == name && stored.has_content(file.bytes, &file.sha256))
            .map(|stored| (stored.id.clone(), DriveForm::Original));
        let copy = match original {
            Some(copy) => Some(copy),
            None if is_flac_candidate(file) => flac_copy_of(folder, file, held, drive).await?,
            None => None,
        };
        let (drive_file_id, drive_form) = copy.ok_or(DriveError::NotFound {
            what: "a copy of a manifest file in the call's Drive folder",
        })?;
        files.push(ArchivedFile {
            relative_path: file.relative_path.clone(),
            drive_file_id,
            bytes: file.bytes,
            sha256: file.sha256.clone(),
            drive_form,
        });
    }
    Ok(ArchiveReceipt {
        drive_folder_id: drive_folder_id.clone(),
        drive_account: Some(drive.account().clone()),
        files,
    })
}

/// The oldest FLAC beside the stem `file` at Drive that decodes to the manifest's bytes.
async fn flac_copy_of(
    folder: &Path,
    file: &MediaFile,
    held: &[RemoteFile],
    drive: &DriveClient,
) -> Result<Option<(DriveFileId, DriveForm)>, ArchiveError> {
    let name = flac_name(file.relative_path.parts().1);
    let staged = staged_flac_path(&local_path(folder, &file.relative_path), StagedFor::Check);
    for stored in held.iter().filter(|stored| stored.name == name) {
        let (Some(bytes), Some(sha256)) = (stored.size_bytes, stored.sha256.as_ref()) else {
            continue;
        };
        let decodes_to_stem = downloaded_flac_is(&staged, stored, file, drive).await;
        let removed = remove_staged(&staged).await;
        let decodes_to_stem = decodes_to_stem?;
        removed?;
        if decodes_to_stem {
            let drive_form = DriveForm::Flac {
                bytes,
                sha256: sha256.clone(),
            };
            return Ok(Some((stored.id.clone(), drive_form)));
        }
    }
    Ok(None)
}

/// Whether the Drive file `stored`, downloaded into `staged`, is the bytes Drive reports and
/// decodes to the stem `file`.
async fn downloaded_flac_is(
    staged: &Path,
    stored: &RemoteFile,
    file: &MediaFile,
    drive: &DriveClient,
) -> Result<bool, ArchiveError> {
    remove_staged(staged).await?;
    // `create_new` fails on an existing file or symlink, so the staged file is ours alone.
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged)
        .await
        .map_err(ArchiveError::local_file(staged))?;
    drive.download(&stored.id, staged).await?;
    // The receipt will name Drive's size and SHA-256, so the decoded bytes must be those.
    let downloaded = local_stamp(staged).await?;
    if !stored.has_content(downloaded.bytes, &downloaded.sha256) {
        return Ok(false);
    }
    Ok(decoded_stamp(staged)
        .await?
        .is_some_and(|decoded| decoded.bytes == file.bytes && decoded.sha256 == file.sha256))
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
        let (folder_names, name) = relative_path.parts();
        let parent = self.folder_id(&folder_names, drive).await?;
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
