//! The archive receipts, in the queue's SQLite file. A receipt holds the Drive file ids a
//! restore needs, and it must outlive the call folder: the purge deletes the folder's files.

use lifefs_core::CallKey;
use lifefs_media_archive::ArchiveReceipt;
use rusqlite::{OptionalExtension as _, params};

use crate::error::DesktopJobError;
use crate::queue::DesktopJobQueue;

pub(crate) const RECEIPT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS archive_receipts (
    call_key      TEXT PRIMARY KEY,
    receipt_json  TEXT NOT NULL,
    archived_at   TEXT NOT NULL
);
";

impl DesktopJobQueue {
    /// Stores the receipt of a verified archive. A call archived again keeps its newest receipt.
    ///
    /// # Errors
    ///
    /// Returns `LineJson` or the database error.
    pub fn save_archive_receipt(
        &self,
        call_key: &CallKey,
        receipt: &ArchiveReceipt,
    ) -> Result<(), DesktopJobError> {
        let receipt_json = serde_json::to_string(receipt).map_err(DesktopJobError::LineJson)?;
        let archived_at = jiff::Timestamp::now().to_string();
        self.lock().execute(
            "INSERT INTO archive_receipts (call_key, receipt_json, archived_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (call_key) DO UPDATE SET receipt_json = ?2, archived_at = ?3",
            params![call_key.as_str(), receipt_json, archived_at],
        )?;
        Ok(())
    }

    /// The receipt `restore_call` needs for `call_key`. `None` when the call was never archived.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `LineJson` when the stored receipt does not read.
    pub fn archive_receipt(
        &self,
        call_key: &CallKey,
    ) -> Result<Option<ArchiveReceipt>, DesktopJobError> {
        let stored: Option<String> = self
            .lock()
            .query_row(
                "SELECT receipt_json FROM archive_receipts WHERE call_key = ?1",
                params![call_key.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        stored
            .map(|receipt_json| {
                serde_json::from_str(&receipt_json).map_err(DesktopJobError::LineJson)
            })
            .transpose()
    }
}
