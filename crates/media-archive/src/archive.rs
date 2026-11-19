//! Upload of one finalized call folder. From mc `crates/pipeline/src/archive/mod.rs`, without
//! the FLAC step and the `drive.json` state: the caller owns the `CallMedia` state.

use std::path::{Path, PathBuf};

use lifefs_core::{MediaFile, MediaManifest, MediaRole};

use crate::checksum::local_stamp;
use crate::drive::{DriveClient, RemoteFile};
use crate::error::{ArchiveError, DriveError};
use crate::receipt::{ArchiveReceipt, ArchivedFile};

/// Uploads every file of `manifest` from `folder` into one Drive folder, and checks the size and
/// SHA-256 that Drive reports for each against the manifest. Local files are only read. A file
/// that Drive already holds with the right content is not sent again, so a failed run can be
/// repeated. The receipt covers the manifest's files only, not other files in `folder`.
///
/// # Errors
/// [`ArchiveError`] when the manifest lists no call video and no mixed audio (an empty manifest
/// included), a local file differs from the manifest, Drive refuses a request, or a
/// copy at Drive differs from the manifest. No receipt means the archive is not verified.
pub async fn archive_call(
    folder: &Path,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    // An empty receipt would read as a verified archive and let the purge delete the folder.
    if !manifest.files.iter().any(|file| is_call_media(file.role)) {
        return Err(ArchiveError::NoCallMedia);
    }
    let call_folder_name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DriveError::Other {
            message: "the call folder has no readable name".to_owned(),
        })?;
    let drive_folder_id = drive.ensure_call_folder(call_folder_name).await?;
    let mut files = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        files.push(archive_file(folder, file, &drive_folder_id, drive).await?);
    }
    Ok(ArchiveReceipt {
        drive_folder_id,
        files,
    })
}

async fn archive_file(
    folder: &Path,
    file: &MediaFile,
    drive_folder_id: &str,
    drive: &DriveClient,
) -> Result<ArchivedFile, ArchiveError> {
    let parts = path_parts(&file.relative_path)?;
    let local_path = local_path(folder, &parts);
    let expected_sha256 = file.sha256.to_ascii_lowercase();
    // A file that changed after finalize must not be recorded as the manifest's file.
    let local = local_stamp(&local_path).await?;
    if local.bytes != file.bytes {
        return Err(local_mismatch(file, "size"));
    }
    if local.sha256 != expected_sha256 {
        return Err(local_mismatch(file, "SHA-256"));
    }
    let Some((name, parent_names)) = parts.split_last() else {
        return Err(outside_folder(&file.relative_path));
    };
    let mut parent = drive_folder_id.to_owned();
    for parent_name in parent_names {
        parent = drive.ensure_folder(parent_name, &parent).await?;
    }
    let held = drive.find_file(name, &parent).await?;
    let uploaded = match held {
        Some(held) if has_content(&held, file.bytes, &expected_sha256) => held,
        Some(_) | None => drive.upload(&local_path, name, &parent, file.bytes).await?,
    };
    // Read the metadata again: the check must rest on what Drive stores, not on an upload reply.
    let stored = drive.file(&uploaded.id).await?;
    verify_stored(&stored, file, &expected_sha256)?;
    Ok(ArchivedFile {
        relative_path: file.relative_path.clone(),
        drive_file_id: stored.id,
        bytes: file.bytes,
        sha256: expected_sha256,
    })
}

fn is_call_media(role: MediaRole) -> bool {
    match role {
        MediaRole::CallVideo | MediaRole::MixedAudio => true,
        MediaRole::LocalStem | MediaRole::RemoteStem | MediaRole::FinalizeRecord => false,
    }
}

fn has_content(remote: &RemoteFile, bytes: u64, sha256: &str) -> bool {
    remote.size_bytes == Some(bytes) && remote.sha256.as_deref() == Some(sha256)
}

fn verify_stored(
    stored: &RemoteFile,
    file: &MediaFile,
    expected_sha256: &str,
) -> Result<(), ArchiveError> {
    if stored.is_trashed {
        return Err(DriveError::Trashed {
            file_id: stored.id.clone(),
        }
        .into());
    }
    if stored.size_bytes != Some(file.bytes) {
        return Err(ArchiveError::VerificationFailed {
            relative_path: file.relative_path.clone(),
            field: "size",
            expected: file.bytes.to_string(),
            actual: stored
                .size_bytes
                .map_or_else(|| "none".to_owned(), |bytes| bytes.to_string()),
        });
    }
    if stored.sha256.as_deref() != Some(expected_sha256) {
        return Err(ArchiveError::VerificationFailed {
            relative_path: file.relative_path.clone(),
            field: "SHA-256",
            expected: expected_sha256.to_owned(),
            actual: stored.sha256.clone().unwrap_or_else(|| "none".to_owned()),
        });
    }
    Ok(())
}

fn local_mismatch(file: &MediaFile, field: &'static str) -> ArchiveError {
    ArchiveError::LocalMismatch {
        role: file.role,
        relative_path: file.relative_path.clone(),
        field,
    }
}

fn outside_folder(relative_path: &str) -> ArchiveError {
    ArchiveError::PathOutsideFolder {
        relative_path: relative_path.to_owned(),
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
        Err(outside_folder(relative_path))
    }
}

pub(crate) fn local_path(folder: &Path, parts: &[&str]) -> PathBuf {
    parts
        .iter()
        .fold(folder.to_owned(), |path, part| path.join(part))
}
