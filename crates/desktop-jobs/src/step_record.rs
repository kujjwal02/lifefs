//! The record a job step leaves in the call folder when it is done, so a run that starts over
//! skips the step. A record appears whole or not at all.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::DesktopJobError;

/// The record at `folder/file_name`. `None` when the step has not finished, or when the file
/// does not read as this build's record: the step then runs again and writes it anew.
pub(crate) fn saved_record<Record: DeserializeOwned>(
    folder: &Path,
    file_name: &str,
) -> Option<Record> {
    let text = std::fs::read_to_string(folder.join(file_name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes `record` to `folder/file_name`.
///
/// # Errors
///
/// Returns `LineJson`, or `WriteFile` when the file cannot be written.
pub(crate) fn save_record<Record: Serialize>(
    folder: &Path,
    file_name: &str,
    record: &Record,
) -> Result<(), DesktopJobError> {
    let text = serde_json::to_string(record).map_err(DesktopJobError::LineJson)?;
    let path = folder.join(file_name);
    let partial_path = folder.join(format!("{file_name}.partial"));
    std::fs::write(&partial_path, text).map_err(|source| DesktopJobError::WriteFile {
        path: partial_path.clone(),
        source,
    })?;
    std::fs::rename(&partial_path, &path)
        .map_err(|source| DesktopJobError::WriteFile { path, source })
}
