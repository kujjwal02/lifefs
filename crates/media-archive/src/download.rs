//! The download of one Drive file into a staged file, from mc `drive.rs` (`download`:726).

use std::path::Path;

use lifefs_core::DriveFileId;
use tokio::io::AsyncWriteExt as _;

use crate::drive::{DriveClient, network_error};
use crate::drive_files::file_url;
use crate::error::ArchiveError;

impl<Root> DriveClient<Root> {
    /// Streams Drive file `id` into `staged_path`, a file the caller created. The caller hashes
    /// the file on disk and gives it its final name. No total timeout: a 2 GB video takes as long
    /// as the link needs, and the client's read timeout ends a stalled stream.
    pub(crate) async fn download(
        &self,
        id: &DriveFileId,
        staged_path: &Path,
    ) -> Result<(), ArchiveError> {
        let url = file_url(id);
        let mut response = self
            .call("the file", |http| http.get(&url).query(&[("alt", "media")]))
            .await?;
        // No `create`: the caller made the file with `create_new`, so no other file is truncated.
        let mut staged = tokio::fs::OpenOptions::new()
            .write(true)
            .open(staged_path)
            .await
            .map_err(ArchiveError::local_file(staged_path))?;
        while let Some(block) = response.chunk().await.map_err(network_error)? {
            staged
                .write_all(&block)
                .await
                .map_err(ArchiveError::local_file(staged_path))?;
        }
        staged
            .sync_all()
            .await
            .map_err(ArchiveError::local_file(staged_path))
    }
}
