//! The local file of one upload, read in order and hashed once per byte, so the SHA-256 of the
//! bytes sent is known when the upload ends.

use std::io::SeekFrom;
use std::path::Path;

use lifefs_core::Sha256Hex;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use super::CHUNK_BYTES;
use crate::error::ArchiveError;

/// The local file, read in order and hashed once per byte.
pub(super) struct LocalSource {
    file: tokio::fs::File,
    hasher: Sha256,
    hashed_bytes: u64,
}

impl LocalSource {
    pub(super) async fn open(path: &Path) -> Result<Self, ArchiveError> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(ArchiveError::local_file(path))?;
        Ok(Self {
            file,
            hasher: Sha256::new(),
            hashed_bytes: 0,
        })
    }

    /// The bytes at `offset`. Bytes past the hashed end go into the hash; a resumed session
    /// first hashes the bytes Drive already holds.
    pub(super) async fn read_chunk(
        &mut self,
        path: &Path,
        offset: u64,
        chunk_bytes: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        while self.hashed_bytes < offset {
            let prefix_bytes = CHUNK_BYTES.min(offset - self.hashed_bytes);
            let start = self.hashed_bytes;
            let prefix = self.read_at(path, start, prefix_bytes).await?;
            self.absorb(start, &prefix);
        }
        let chunk = self.read_at(path, offset, chunk_bytes).await?;
        self.absorb(offset, &chunk);
        Ok(chunk)
    }

    async fn read_at(
        &mut self,
        path: &Path,
        offset: u64,
        bytes: u64,
    ) -> Result<Vec<u8>, ArchiveError> {
        let mut block = vec![0; usize::try_from(bytes).unwrap_or(usize::MAX)];
        self.file
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(ArchiveError::local_file(path))?;
        self.file
            .read_exact(&mut block)
            .await
            .map_err(ArchiveError::local_file(path))?;
        Ok(block)
    }

    /// Hashes the part of `block` (read at `offset`) past the hashed end. `read_chunk` first
    /// hashes every byte before `offset`, so no gap is left in the hash.
    fn absorb(&mut self, offset: u64, block: &[u8]) {
        let skip = usize::try_from(self.hashed_bytes.saturating_sub(offset)).unwrap_or(usize::MAX);
        if let Some(fresh) = block.get(skip..) {
            self.hasher.update(fresh);
            self.hashed_bytes += fresh.len() as u64;
        }
    }

    pub(super) fn sha256(&self) -> Sha256Hex {
        Sha256Hex::of_digest(&self.hasher.clone().finalize().into())
    }
}
