//! One file to or from the archive's Drive, outside a call folder: `lifefs drive upload` and
//! `lifefs drive download`. Both check the size and SHA-256 against Drive's, as the call
//! archive does.

use std::path::Path;

use lifefs_core::{DriveFileId, MediaPath, MediaRole, Sha256Hex};

use crate::checksum::local_stamp;
use crate::drive::DriveClient;
use crate::error::{ArchiveError, DriveError};
use crate::sessions::SessionBook;
use crate::upload::UploadFile;

/// A file the archive's Drive now holds, with the size and SHA-256 Drive reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub id: DriveFileId,
    pub bytes: u64,
    pub sha256: Sha256Hex,
    pub web_view_link: String,
}

/// A file written to disk, with the size and SHA-256 read back from the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

impl DriveClient {
    /// Uploads `local` into `<root_folder>/<folder_path...>` and checks the copy against the
    /// file's own size and SHA-256. Missing folders are created. A killed run's upload session
    /// is kept beside `local` and resumed by the next run. Each call makes a new Drive file, as
    /// Drive allows equal names.
    ///
    /// # Errors
    /// [`ArchiveError`] for an unreadable or changing local file, a Drive refusal, or a Drive
    /// copy with other bytes than the local file.
    pub async fn upload_file(
        &self,
        local: &Path,
        folder_path: &[&str],
    ) -> Result<UploadedFile, ArchiveError> {
        let name = file_name(local)?;
        let relative_path = MediaPath::parse(name).map_err(|_unnamed| not_a_file(local))?;
        let stamp = local_stamp(local).await?;
        let mut parent = self.ensure_archive_root().await?;
        for folder_name in folder_path {
            parent = self.ensure_folder(folder_name, &parent).await?;
        }
        let book_folder = local
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty());
        let mut sessions = SessionBook::open(book_folder.unwrap_or_else(|| Path::new("."))).await;
        let upload = UploadFile {
            local_path: local,
            relative_path: &relative_path,
            name,
            parent: &parent,
            // The role only words a local mismatch, which is rewritten below.
            role: MediaRole::FinalizeRecord,
            bytes: stamp.bytes,
            sha256: &stamp.sha256,
            flac_of: None,
        };
        let stored = match self.upload(&upload, &mut sessions).await {
            Ok(stored) => stored,
            Err(ArchiveError::LocalMismatch { .. }) => {
                return Err(ArchiveError::LocalFile {
                    path: local.to_path_buf(),
                    source: std::io::Error::other("the file changed while it was uploaded"),
                });
            }
            Err(error) => return Err(error),
        };
        if !stored.has_content(stamp.bytes, &stamp.sha256) {
            return Err(ArchiveError::VerificationFailed {
                field: "size or SHA-256",
                expected: format!("{} bytes, {}", stamp.bytes, stamp.sha256.as_str()),
                actual: format!(
                    "{} bytes, {}",
                    stored
                        .size_bytes
                        .map_or_else(|| "none".to_owned(), |bytes| bytes.to_string()),
                    stored.sha256.as_ref().map_or("none", Sha256Hex::as_str),
                ),
            });
        }
        Ok(UploadedFile {
            web_view_link: format!("https://drive.google.com/file/d/{}/view", stored.id),
            id: stored.id,
            bytes: stamp.bytes,
            sha256: stamp.sha256,
        })
    }
}

impl<Root> DriveClient<Root> {
    /// Downloads Drive file `id` to `dest`, which must not exist. Drive's size and SHA-256 are
    /// the file's expected ones; a download that differs is removed again.
    ///
    /// # Errors
    /// [`ArchiveError`] for a Drive refusal, a folder, a trashed file or one with no checksum
    /// (a Google Docs file), an existing `dest`, or bytes that differ from Drive's.
    pub async fn download_file(
        &self,
        id: &DriveFileId,
        dest: &Path,
    ) -> Result<DownloadedFile, ArchiveError> {
        let remote = self.file(id).await?;
        if remote.is_folder || remote.is_trashed {
            return Err(DriveError::NotFound { what: "the file" }.into());
        }
        let (Some(bytes), Some(sha256)) = (remote.size_bytes, remote.sha256.as_ref()) else {
            return Err(DriveError::Other {
                message:
                    "Drive reports no size or SHA-256 for this file, so a copy cannot be checked"
                        .to_owned(),
            }
            .into());
        };
        // `create_new` leaves a file that already exists untouched.
        tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .await
            .map_err(ArchiveError::local_file(dest))?;
        let written = self.download_and_check(id, dest, bytes, sha256).await;
        if written.is_err() {
            // A partial or wrong file is no copy of Drive's.
            let _removed = tokio::fs::remove_file(dest).await;
        }
        written?;
        Ok(DownloadedFile {
            name: remote.name,
            bytes,
            sha256: sha256.clone(),
        })
    }

    async fn download_and_check(
        &self,
        id: &DriveFileId,
        dest: &Path,
        bytes: u64,
        sha256: &Sha256Hex,
    ) -> Result<(), ArchiveError> {
        self.download(id, dest).await?;
        let on_disk = local_stamp(dest).await?;
        if on_disk.bytes != bytes {
            return Err(ArchiveError::VerificationFailed {
                field: "size",
                expected: bytes.to_string(),
                actual: on_disk.bytes.to_string(),
            });
        }
        if on_disk.sha256 != *sha256 {
            return Err(ArchiveError::VerificationFailed {
                field: "SHA-256",
                expected: sha256.as_str().to_owned(),
                actual: on_disk.sha256.as_str().to_owned(),
            });
        }
        Ok(())
    }
}

fn file_name(local: &Path) -> Result<&str, ArchiveError> {
    local
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| not_a_file(local))
}

fn not_a_file(local: &Path) -> ArchiveError {
    ArchiveError::LocalFile {
        path: local.to_path_buf(),
        source: std::io::Error::other("the path names no file with a plain UTF-8 name"),
    }
}
