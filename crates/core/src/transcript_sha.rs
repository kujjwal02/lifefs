//! The SHA-256 of a stored transcript's JSON. A rerun can replace the transcript of an input
//! revision, so this hash, not the revision, names the transcript an extraction read.

use sha2::{Digest as _, Sha256};

/// The SHA-256 of a transcript's JSON text, as the transcribe step stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TranscriptSha256([u8; 32]);

/// A stored transcript hash that is not 32 bytes long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a transcript SHA-256 is 32 bytes, not {byte_count}")]
pub struct TranscriptSha256Error {
    pub byte_count: usize,
}

impl TranscriptSha256 {
    /// The hash of `transcript_json`, the text the store keeps.
    #[must_use]
    pub fn of_json_text(transcript_json: &str) -> Self {
        Self(Sha256::digest(transcript_json.as_bytes()).into())
    }

    /// A hash read back from the store.
    ///
    /// # Errors
    /// [`TranscriptSha256Error`] when `stored` is not 32 bytes long.
    pub fn from_stored(stored: &[u8]) -> Result<Self, TranscriptSha256Error> {
        <[u8; 32]>::try_from(stored)
            .map(Self)
            .map_err(|_| TranscriptSha256Error {
                byte_count: stored.len(),
            })
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}
