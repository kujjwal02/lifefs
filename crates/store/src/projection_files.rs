//! Files a note export wrote, one row each.

use jiff::Timestamp;
use lifefs_core::MeetingId;

use sqlx::Row;
use time::OffsetDateTime;

use crate::{Error, Result, Store, clock};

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
        let note_revision = i32::try_from(file.note_revision).map_err(|_| Error::Corrupt {
            field: "note_revision",
        })?;
        let file_bytes = i64::try_from(file.file_bytes).map_err(|_| Error::Corrupt {
            field: "file_bytes",
        })?;
        let row = sqlx::query(
            "INSERT INTO projection_files
               (meeting_id, note_revision, file_path, file_sha256, file_bytes)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING exported_at",
        )
        .bind(file.meeting.as_uuid())
        .bind(note_revision)
        .bind(&file.file_path)
        .bind(&file.file_sha256)
        .bind(file_bytes)
        .fetch_one(&self.pool)
        .await?;
        let exported_at: OffsetDateTime = row.try_get("exported_at")?;
        Ok(ProjectionFile {
            meeting: file.meeting,
            note_revision: file.note_revision,
            file_path: file.file_path.clone(),
            file_sha256: file.file_sha256.clone(),
            file_bytes: file.file_bytes,
            exported_at: clock::from_db(exported_at, "exported_at")?,
        })
    }
}
