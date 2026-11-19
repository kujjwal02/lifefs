//! Speech-to-text replies saved in the call folder's `stt/`, so a killed run asks for no window
//! twice. A saved reply is reused only when it was asked with the same options for the same
//! samples.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::error::DesktopJobError;

const REPLY_FOLDER_NAME: &str = "stt";

/// A reply as saved in `stt/`, with what it was asked with.
#[derive(Serialize, Deserialize)]
struct SavedReply {
    /// The provider, model, language, options and audio encoding of the request.
    request_key: String,
    /// SHA-256 of the samples sent, so a stem file rewritten to the same size makes the reply
    /// stale.
    samples_sha256: String,
    reply: serde_json::Value,
}

/// Hex SHA-256 of the samples as little-endian bytes.
pub(crate) fn samples_sha256(samples: &[i16]) -> String {
    let mut hasher = Sha256::new();
    for sample in samples {
        hasher.update(sample.to_le_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The reply saved as `file_name`, when it answers `request_key` for these samples.
pub(crate) fn saved_reply(
    folder: &Path,
    file_name: &str,
    request_key: &str,
    samples_sha256: &str,
) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(reply_path(folder, file_name)).ok()?;
    let saved: SavedReply = serde_json::from_str(&text).ok()?;
    (saved.request_key == request_key && saved.samples_sha256 == samples_sha256)
        .then_some(saved.reply)
}

/// Saves `reply` as `file_name`. The file appears whole or not at all.
///
/// # Errors
///
/// Returns `WriteFile` when the folder or the file cannot be written.
pub(crate) fn save_reply(
    folder: &Path,
    file_name: &str,
    request_key: &str,
    samples_sha256: &str,
    reply: &serde_json::Value,
) -> Result<(), DesktopJobError> {
    let saved = SavedReply {
        request_key: request_key.to_owned(),
        samples_sha256: samples_sha256.to_owned(),
        reply: reply.clone(),
    };
    let text = serde_json::to_string(&saved).map_err(DesktopJobError::LineJson)?;
    let path = reply_path(folder, file_name);
    let write_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| DesktopJobError::WriteFile { path, source }
    };
    std::fs::create_dir_all(folder.join(REPLY_FOLDER_NAME))
        .map_err(write_error(&folder.join(REPLY_FOLDER_NAME)))?;
    let partial_path = path.with_extension("json.partial");
    std::fs::write(&partial_path, text).map_err(write_error(&partial_path))?;
    std::fs::rename(&partial_path, &path).map_err(write_error(&path))
}

fn reply_path(folder: &Path, file_name: &str) -> PathBuf {
    folder.join(REPLY_FOLDER_NAME).join(file_name)
}
