//! Saved speech-to-text replies. The key is the request options plus the SHA-256 of the samples
//! sent. A rerun with the same options over the same samples reads the saved reply and sends no
//! request.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::SpeechToText;
use crate::ogg_opus::{hex_sha256, lower_hex};

/// What a saved reply must match to be reused.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReplyCacheKey {
    /// `SpeechToText::request_key`: the provider, model, language, options and audio encoding.
    pub request_key: String,
    /// `samples_sha256` of the samples the request carried.
    pub samples_sha256: String,
}

impl ReplyCacheKey {
    /// The key of the reply `provider` gives for `samples`.
    #[must_use]
    pub fn of(provider: &impl SpeechToText, samples: &[i16]) -> Self {
        Self {
            request_key: provider.request_key(),
            samples_sha256: samples_sha256(samples),
        }
    }

    /// A file name for the saved reply: the hex SHA-256 of both parts, then `.json`. The request
    /// key holds `?`, `&` and `/`, so it cannot be a file name itself.
    #[must_use]
    pub fn file_name(&self) -> String {
        let joined = format!("{}\n{}", self.request_key, self.samples_sha256);
        format!("{}.json", hex_sha256(joined.as_bytes()))
    }
}

/// SHA-256 of `samples` as little-endian bytes, in hex: what a saved reply records of the audio
/// it answers.
#[must_use]
pub fn samples_sha256(samples: &[i16]) -> String {
    let mut hasher = Sha256::new();
    for sample in samples {
        hasher.update(sample.to_le_bytes());
    }
    lower_hex(&hasher.finalize())
}

/// The replies saved in one folder, one file per key. The caller owns the folder and deletes it.
#[derive(Debug, Clone)]
pub struct ReplyCache {
    folder: PathBuf,
}

/// Why a saved reply could not be read or a reply could not be saved. Holds the path, never
/// the reply; the path holds the home folder, so a caller logs the variant, not the text. Kept
/// apart from `SttError`: a cache failure is local disk trouble, never a provider reply.
#[derive(Debug, thiserror::Error)]
pub enum ReplyCacheError {
    #[error("could not read {path}: {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    WriteFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the reply does not encode as JSON: {0}")]
    Encode(serde_json::Error),
}

/// A reply as saved, with what it was asked with.
#[derive(Serialize, Deserialize)]
struct SavedReply {
    /// The provider, model, language, options and audio encoding of the request.
    request_key: String,
    /// SHA-256 of the samples sent, so a stem file rewritten to the same size makes the reply
    /// stale.
    samples_sha256: String,
    reply: serde_json::Value,
}

impl ReplyCache {
    /// The cache in `folder`. Nothing is created until the first save.
    #[must_use]
    pub fn at(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// The reply saved for `key`, when one is. A missing file, a file that does not parse, or
    /// one saved for another request counts as no reply; the next save replaces it.
    ///
    /// # Errors
    ///
    /// Returns `ReadFile` when the file exists but cannot be read, so the caller does not pay
    /// for a request the cache may hold.
    pub fn saved(&self, key: &ReplyCacheKey) -> Result<Option<serde_json::Value>, ReplyCacheError> {
        let path = self.path_of(key);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ReplyCacheError::ReadFile { path, source }),
        };
        let Ok(saved) = serde_json::from_slice::<SavedReply>(&bytes) else {
            return Ok(None);
        };
        Ok(
            (saved.request_key == key.request_key && saved.samples_sha256 == key.samples_sha256)
                .then_some(saved.reply),
        )
    }

    /// Saves `reply` under `key`. The file appears whole or not at all: each save writes and
    /// syncs its own temporary file, then renames it over the key's file.
    ///
    /// # Errors
    ///
    /// Returns `WriteFile` when the folder or the file cannot be written.
    pub fn save(
        &self,
        key: &ReplyCacheKey,
        reply: &serde_json::Value,
    ) -> Result<(), ReplyCacheError> {
        let saved = SavedReply {
            request_key: key.request_key.clone(),
            samples_sha256: key.samples_sha256.clone(),
            reply: reply.clone(),
        };
        let text = serde_json::to_vec(&saved).map_err(ReplyCacheError::Encode)?;
        std::fs::create_dir_all(&self.folder).map_err(write_error(&self.folder))?;
        let path = self.path_of(key);
        let mut partial =
            tempfile::NamedTempFile::new_in(&self.folder).map_err(write_error(&self.folder))?;
        partial
            .write_all(&text)
            .and_then(|()| partial.as_file().sync_all())
            .map_err(write_error(partial.path()))?;
        partial
            .persist(&path)
            .map(drop)
            .map_err(|error| write_error(&path)(error.error))
    }

    fn path_of(&self, key: &ReplyCacheKey) -> PathBuf {
        self.folder.join(key.file_name())
    }
}

fn write_error(path: &Path) -> impl FnOnce(std::io::Error) -> ReplyCacheError {
    let path = path.to_path_buf();
    move |source| ReplyCacheError::WriteFile { path, source }
}
