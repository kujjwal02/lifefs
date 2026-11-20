//! SHA-256 of a local file, read in blocks so a call video never sits in memory.

use std::path::Path;

use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;

use crate::error::ArchiveError;

const READ_BLOCK_BYTES: usize = 1024 * 1024;

/// Size in bytes and lowercase hex SHA-256 of one local file.
pub(crate) struct LocalStamp {
    pub bytes: u64,
    pub sha256: String,
}

pub(crate) async fn local_stamp(path: &Path) -> Result<LocalStamp, ArchiveError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(ArchiveError::local_file(path))?;
    let mut hasher = Sha256::new();
    let mut block = vec![0; READ_BLOCK_BYTES];
    let mut bytes: u64 = 0;
    loop {
        let read = file
            .read(&mut block)
            .await
            .map_err(ArchiveError::local_file(path))?;
        if read == 0 {
            break;
        }
        hasher.update(block.get(..read).unwrap_or_default());
        bytes += read as u64;
    }
    Ok(LocalStamp {
        bytes,
        sha256: hex(&hasher.finalize()),
    })
}

pub(crate) fn hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    digest
        .iter()
        .fold(String::with_capacity(digest.len() * 2), |mut text, byte| {
            // Writing to a String cannot fail.
            let _infallible = write!(text, "{byte:02x}");
            text
        })
}
