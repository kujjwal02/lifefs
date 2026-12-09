//! The purge record that says when a call folder's media went. From mc
//! `crates/call-folder/src/media.rs`; it does IO, so it lives here and not in `lifefs-core`
//! (decision 60).

use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::error::ArchiveError;

/// In each purged call folder.
const PURGE_RECORD_FILE_NAME: &str = "media-purge.json";

/// Raised when the purge record changes in a way an older reader would misread.
const PURGE_RECORD_SCHEMA_VERSION: u32 = 1;

/// Written into the call folder by the purge before it deletes anything, so the folder still
/// says what it held and when the media went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeRecord {
    pub schema_version: u32,
    pub purged_at: Timestamp,
    pub call_ended_at: Timestamp,
    /// The `reported_at` of the `media_restored` line a restore began to send. A rerun after a
    /// lost reply resends it, so the line keeps one external id and the retention restarts once.
    #[serde(default)]
    pub restore_reported_at: Option<Timestamp>,
}

impl PurgeRecord {
    #[must_use]
    pub const fn new(purged_at: Timestamp, call_ended_at: Timestamp) -> Self {
        Self {
            schema_version: PURGE_RECORD_SCHEMA_VERSION,
            purged_at,
            call_ended_at,
            restore_reported_at: None,
        }
    }

    /// The folder's purge record. A missing, unreadable or newer record counts as none.
    #[must_use]
    pub fn read(folder: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(folder.join(PURGE_RECORD_FILE_NAME)).ok()?;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|record| record.schema_version <= PURGE_RECORD_SCHEMA_VERSION)
    }

    /// Writes the record into `folder` under a staged name, renames it into place and syncs the
    /// folder, so a whole record is on disk before the first delete and a crash leaves no half
    /// record.
    ///
    /// # Errors
    /// [`ArchiveError::LocalFile`] when the file cannot be written.
    pub fn write(&self, folder: &Path) -> Result<(), ArchiveError> {
        let path = folder.join(PURGE_RECORD_FILE_NAME);
        let staged = folder.join(format!("{PURGE_RECORD_FILE_NAME}.writing"));
        let text = serde_json::to_vec_pretty(self).map_err(std::io::Error::other);
        let written = text.and_then(|text| {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&staged)?;
            file.write_all(&text)?;
            file.sync_all()?;
            std::fs::rename(&staged, &path)?;
            std::fs::File::open(folder)?.sync_all()
        });
        written.map_err(ArchiveError::local_file(&path))
    }

    /// Removes the purge record from `folder` after a restore put its media back, so the next
    /// purge writes its own time. A folder with no record is no error.
    ///
    /// # Errors
    /// [`ArchiveError::LocalFile`] when the file cannot be removed.
    pub fn remove(folder: &Path) -> Result<(), ArchiveError> {
        let path = folder.join(PURGE_RECORD_FILE_NAME);
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(ArchiveError::local_file(&path)(error))
            }
            Ok(()) | Err(_) => Ok(()),
        }
    }
}
