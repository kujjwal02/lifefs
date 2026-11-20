//! Upload of one finalized call folder. From mc `crates/pipeline/src/archive/mod.rs`, without
//! the FLAC step and the `drive.json` state: the caller owns the `CallMedia` state.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lifefs_core::{MediaFile, MediaManifest, MediaRole};

use crate::drive::DriveClient;
use crate::drive_files::RemoteFile;
use crate::error::{ArchiveError, DriveError};
use crate::lock::ArchiveLock;
use crate::receipt::{ArchiveReceipt, ArchivedFile};
use crate::sessions::SessionBook;
use crate::upload::UploadFile;
use crate::verify::verify_call;

/// Uploads every file of `manifest` from `folder` into one Drive folder, then lists that folder
/// and checks the size and SHA-256 Drive reports for each file against the manifest. Local
/// files are only read. A file that Drive already holds with the manifest's content is not sent
/// again, and a send cut off by a killed run goes on from the bytes Drive holds, so a failed run
/// can be repeated. The receipt covers the manifest's files only, not other files in `folder`.
///
/// # Errors
/// [`ArchiveError`] when the manifest lists no call video and no mixed audio (an empty manifest
/// included), another run holds the folder (`Busy`), a local file differs from the manifest,
/// Drive refuses a request, or a copy at Drive differs from the manifest. No receipt means the
/// archive is not verified.
pub async fn archive_call(
    folder: &Path,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    require_call_media(manifest)?;
    let _lock = ArchiveLock::take(folder)?;
    let call_folder_name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DriveError::Other {
            message: "the call folder has no readable name".to_owned(),
        })?;
    let drive_folder_id = drive.ensure_call_folder(call_folder_name).await?;
    let mut run = ArchiveRun {
        folder,
        drive_folder_id: &drive_folder_id,
        drive,
        sessions: SessionBook::open(folder).await,
        held: BTreeMap::new(),
    };
    let mut files = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        files.push(run.archive_file(file).await?);
    }
    run.sessions.clear()?;
    let receipt = ArchiveReceipt {
        drive_folder_id,
        files,
    };
    // The check rests on what Drive stores after the whole run, not on upload replies: a file
    // moved or trashed during a long run fails it.
    verify_call(manifest, &receipt, drive).await?;
    Ok(receipt)
}

/// One archive run under the folder lock.
struct ArchiveRun<'run> {
    folder: &'run Path,
    drive_folder_id: &'run str,
    drive: &'run DriveClient,
    sessions: SessionBook,
    /// What each Drive folder held when the run first looked, by folder id.
    held: BTreeMap<String, Vec<RemoteFile>>,
}

impl ArchiveRun<'_> {
    async fn archive_file(&mut self, file: &MediaFile) -> Result<ArchivedFile, ArchiveError> {
        let parts = path_parts(file.relative_path.as_str())?;
        let Some((name, parent_names)) = parts.split_last() else {
            return Err(ArchiveError::PathOutsideFolder);
        };
        let mut parent = self.drive_folder_id.to_owned();
        for parent_name in parent_names {
            parent = self.drive.ensure_folder(parent_name, &parent).await?;
        }
        let sha256 = file.sha256.as_str().to_owned();
        if !self.held.contains_key(&parent) {
            let held = self.drive.children(&parent).await?;
            self.held.insert(parent.clone(), held);
        }
        // Any copy of the name with the manifest's content will do: a retry after a lost reply
        // reuses it instead of sending one more full copy.
        let reused = self
            .held
            .get(&parent)
            .and_then(|held| {
                held.iter()
                    .find(|held| held.name == *name && held.has_content(file.bytes, &sha256))
            })
            .map(|held| held.id.clone());
        let drive_file_id = if let Some(id) = reused {
            self.sessions.finish(file.relative_path.as_str())?;
            id
        } else {
            let upload = UploadFile {
                local_path: &local_path(self.folder, &parts),
                relative_path: file.relative_path.as_str(),
                name,
                parent: &parent,
                role: file.role,
                bytes: file.bytes,
                sha256: &sha256,
            };
            self.drive.upload(&upload, &mut self.sessions).await?.id
        };
        Ok(ArchivedFile {
            relative_path: file.relative_path.as_str().to_owned(),
            drive_file_id,
            bytes: file.bytes,
            sha256,
        })
    }
}

/// An empty receipt would read as a verified archive and let the purge delete the folder, so a
/// manifest with no call video and no mixed audio is refused everywhere a receipt is made or
/// checked.
pub(crate) fn require_call_media(manifest: &MediaManifest) -> Result<(), ArchiveError> {
    if manifest.files.iter().any(|file| is_call_media(file.role)) {
        Ok(())
    } else {
        Err(ArchiveError::NoCallMedia)
    }
}

fn is_call_media(role: MediaRole) -> bool {
    match role {
        MediaRole::CallVideo | MediaRole::MixedAudio => true,
        MediaRole::LocalStem
        | MediaRole::RemoteStem
        | MediaRole::FinalizeRecord
        | MediaRole::VideoFragment
        | MediaRole::AudioManifest
        | MediaRole::VideoManifest => false,
    }
}

/// The folder and file names of `relative_path`. A manifest or receipt is data from disk, so a
/// path that could leave the call folder is refused before any file is read or written.
pub(crate) fn path_parts(relative_path: &str) -> Result<Vec<&str>, ArchiveError> {
    let parts: Vec<&str> = relative_path.split('/').collect();
    let is_inside = parts.iter().all(|part| {
        !part.is_empty() && *part != "." && *part != ".." && !part.contains(['\\', '\0'])
    });
    if is_inside {
        Ok(parts)
    } else {
        Err(ArchiveError::PathOutsideFolder)
    }
}

pub(crate) fn local_path(folder: &Path, parts: &[&str]) -> PathBuf {
    parts
        .iter()
        .fold(folder.to_owned(), |path, part| path.join(part))
}
