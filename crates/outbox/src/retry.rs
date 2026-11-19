//! Rows that go back to `Pending`: one row the server failed on, put off so the rows behind it
//! drain, and refused rows the user sends again.

use jiff::Timestamp;
use rusqlite::params;

use crate::entry::OutboxEvent;
use crate::store::{ids_in_state, set_state};
use crate::{Outbox, OutboxError, OutboxId};

impl Outbox {
    /// Gives one row back after its own upload failed while the server worked. It counts the
    /// failure and waits until `retry_at`; the rows behind it are claimed first.
    ///
    /// # Errors
    ///
    /// As `mark_sent`.
    pub fn defer(&self, id: OutboxId, retry_at: Timestamp) -> Result<(), OutboxError> {
        self.write(|transaction| {
            set_state(transaction, id, OutboxEvent::TransportFailed)?;
            transaction.execute(
                "UPDATE outbox SET failed_attempts = failed_attempts + 1, due_at_ms = ?2
                 WHERE id = ?1",
                params![id.as_row(), retry_at.as_millisecond()],
            )?;
            Ok(())
        })
    }

    /// Sends every `Rejected` row again, due at once with no failures counted. Returns how many
    /// rows went back to `Pending`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn requeue_rejected(&self) -> Result<u64, OutboxError> {
        self.write(|transaction| {
            let ids = ids_in_state(transaction, "rejected")?;
            for id in &ids {
                set_state(transaction, *id, OutboxEvent::Requeued)?;
                transaction.execute(
                    "UPDATE outbox SET failed_attempts = 0, due_at_ms = 0 WHERE id = ?1",
                    params![id.as_row()],
                )?;
            }
            Ok(ids.len() as u64)
        })
    }
}
