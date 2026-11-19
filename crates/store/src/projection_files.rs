//! Files a note export wrote, one row each.

use jiff::Timestamp;
use lifefs_core::MeetingId;

use crate::{Result, Store};

#[derive(Debug, Clone)]
pub struct NewProjectionFile {
    pub meeting: MeetingId,
    pub note_revision: u32,
    /// Absolute path of the written file.
    pub file_path: String,
    /// Hex SHA-256 of the file.
    pub file_sha256: String,
    pub file_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ProjectionFile {
    pub meeting: MeetingId,
    pub note_revision: u32,
    pub file_path: String,
    pub file_sha256: String,
    pub file_bytes: u64,
    pub exported_at: Timestamp,
}

impl Store {
    /// Records one exported file.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_projection_file(&self, file: &NewProjectionFile) -> Result<ProjectionFile> {
        let _ = file;
        todo!()
    }
}
