//! Speech-to-text replies saved in the call folder's `stt/`, so a killed run asks for no window
//! twice. The folder is deleted once the transcript record is saved. A saved reply is reused only when it was asked with the same options for the same
//! samples.

use std::path::{Path, PathBuf};

use lifefs_stt::ReplyCacheKey;
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::step_record::REPLY_FOLDER_NAME;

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

/// The reply saved for `key`, when one is.
pub(crate) fn saved_reply(folder: &Path, key: &ReplyCacheKey) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(reply_path(folder, key)).ok()?;
    let saved: SavedReply = serde_json::from_str(&text).ok()?;
    (saved.request_key == key.request_key && saved.samples_sha256 == key.samples_sha256)
        .then_some(saved.reply)
}

/// Saves `reply` under `key`. The file appears whole or not at all.
///
/// # Errors
///
/// Returns `WriteFile` when the folder or the file cannot be written.
pub(crate) fn save_reply(
    folder: &Path,
    key: &ReplyCacheKey,
    reply: &serde_json::Value,
) -> Result<(), DesktopJobError> {
    let saved = SavedReply {
        request_key: key.request_key.clone(),
        samples_sha256: key.samples_sha256.clone(),
        reply: reply.clone(),
    };
    let text = serde_json::to_string(&saved).map_err(DesktopJobError::LineJson)?;
    let path = reply_path(folder, key);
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

fn reply_path(folder: &Path, key: &ReplyCacheKey) -> PathBuf {
    folder.join(REPLY_FOLDER_NAME).join(key.file_name())
}
