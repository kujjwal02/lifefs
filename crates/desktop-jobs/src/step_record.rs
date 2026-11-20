//! The record a job step leaves in the call folder when it is done, so a run that starts over
//! skips the step. A record appears whole or not at all, and survives a power cut once saved.

use std::io::Write as _;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::DesktopJobError;

/// The window count of a finished transcribe step. The words themselves are in the outbox.
pub const TRANSCRIPT_RECORD_FILE_NAME: &str = "transcript-record.json";
/// The manifest of a finalized call, as `call_finalize` returned it.
pub const MANIFEST_FILE_NAME: &str = "media-manifest.json";
/// The speakers of a diarised call. It holds voice vectors.
pub const DIARIZATION_FILE_NAME: &str = "diarization.json";
/// What Drive holds of the call, as `archive_call` returned it.
pub const RECEIPT_FILE_NAME: &str = "archive-receipt.json";
/// Speech-to-text replies of a run that has not finished the transcribe step.
pub const REPLY_FOLDER_NAME: &str = "stt";
/// The call language a job pinned at its first run.
pub const LANGUAGE_FILE_NAME: &str = "stt-language.json";

/// The record at `folder/file_name`, or `None` when the step has not finished.
///
/// # Errors
///
/// Returns `UnreadableRecord` when the file exists and cannot be read or parsed. Running the
/// step again could mux or upload a second time, so the caller stops instead.
pub(crate) fn saved_record<Record: DeserializeOwned>(
    folder: &Path,
    file_name: &str,
) -> Result<Option<Record>, DesktopJobError> {
    let path = folder.join(file_name);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(DesktopJobError::UnreadableRecord {
                path,
                detail: error.kind().to_string(),
            });
        }
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| DesktopJobError::UnreadableRecord {
            path,
            // The category and place only: the value serde quotes can be a spoken word.
            detail: format!(
                "{:?} error at line {} column {}",
                error.classify(),
                error.line(),
                error.column()
            ),
        })
}

/// Whether `folder/file_name` exists, read or not.
///
/// # Errors
///
/// Returns `UnreadableRecord` when the file cannot be looked up: a record that may exist must
/// not pass for one that does not.
pub(crate) fn has_record(folder: &Path, file_name: &str) -> Result<bool, DesktopJobError> {
    let path = folder.join(file_name);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(DesktopJobError::UnreadableRecord {
            path,
            detail: error.kind().to_string(),
        }),
    }
}

/// Writes `record` to `folder/file_name` and syncs the file and the folder, so a power cut
/// leaves the old state or the whole record, never an empty file.
///
/// # Errors
///
/// Returns `LineJson`, or `WriteFile` when the file cannot be written or synced.
pub(crate) fn save_record<Record: Serialize>(
    folder: &Path,
    file_name: &str,
    record: &Record,
) -> Result<(), DesktopJobError> {
    let text = serde_json::to_string(record).map_err(DesktopJobError::LineJson)?;
    let path = folder.join(file_name);
    let partial_path = folder.join(format!("{file_name}.partial"));
    let write_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| DesktopJobError::WriteFile { path, source }
    };
    let mut partial = std::fs::File::create(&partial_path).map_err(write_error(&partial_path))?;
    partial
        .write_all(text.as_bytes())
        .and_then(|()| partial.sync_all())
        .map_err(write_error(&partial_path))?;
    drop(partial);
    std::fs::rename(&partial_path, &path).map_err(write_error(&path))?;
    std::fs::File::open(folder)
        .and_then(|directory| directory.sync_all())
        .map_err(write_error(folder))
}

/// Deletes the saved replies once the transcript record holds what they gave.
///
/// # Errors
///
/// Returns `WriteFile` when the folder exists and cannot be removed.
pub(crate) fn delete_saved_replies(folder: &Path) -> Result<(), DesktopJobError> {
    remove_if_present(&folder.join(REPLY_FOLDER_NAME), |path| {
        std::fs::remove_dir_all(path)
    })
}

/// The record files a job leaves in a call folder that hold call content: words, voice
/// vectors or the language. The manifest and the archive receipt hold names, sizes, hashes and
/// Drive ids only; they stay, so a restore from Drive can find the files again.
const RECORD_FILE_NAMES: [&str; 3] = [
    TRANSCRIPT_RECORD_FILE_NAME,
    DIARIZATION_FILE_NAME,
    LANGUAGE_FILE_NAME,
];

/// Deletes every content record and saved reply a job left in `folder`, with the `.partial`
/// file a crash mid-save left, so no words or voice vectors stay after the purge. A file already gone
/// is no error.
///
/// # Errors
///
/// Returns `WriteFile` naming the first file or folder that could not be removed.
pub fn delete_job_records(folder: &Path) -> Result<(), DesktopJobError> {
    for file_name in RECORD_FILE_NAMES {
        remove_if_present(&folder.join(file_name), |path| std::fs::remove_file(path))?;
        remove_if_present(&folder.join(format!("{file_name}.partial")), |path| {
            std::fs::remove_file(path)
        })?;
    }
    remove_if_present(&folder.join(REPLY_FOLDER_NAME), |path| {
        std::fs::remove_dir_all(path)
    })
}

fn remove_if_present(
    path: &Path,
    remove: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<(), DesktopJobError> {
    match remove(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(DesktopJobError::WriteFile {
            path: path.to_path_buf(),
            source,
        }),
    }
}
