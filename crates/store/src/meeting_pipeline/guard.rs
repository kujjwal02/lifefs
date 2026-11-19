//! A hold on one meeting row for a writer outside the job chain.

use lifefs_core::{InputRevision, MeetingId};
use sqlx::{Postgres, Transaction};

use crate::{Error, Result, Store};

/// The meeting row, locked against the chain's writers. Submissions and advances of the meeting wait until the hold is
/// released or dropped, so no job can start while its holder writes the note.
pub struct MeetingHold {
    transaction: Transaction<'static, Postgres>,
    revision: InputRevision,
}

impl MeetingHold {
    /// The meeting's current input revision, read under the lock.
    #[must_use]
    pub const fn revision(&self) -> InputRevision {
        self.revision
    }

    /// Jobs of the meeting that are queued, leased or waiting, on any revision.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn pending_job_count(&mut self, meeting: MeetingId) -> Result<u64> {
        let count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM jobs
               WHERE meeting_id = $1 AND state IN ('queued', 'leased', 'waiting_retry')"#,
            meeting.as_uuid(),
        )
        .fetch_one(&mut *self.transaction)
        .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Ends the hold.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn release(self) -> Result<()> {
        self.transaction.commit().await?;
        Ok(())
    }
}

impl Store {
    /// Locks the meeting row until the returned hold is released or dropped.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`] or [`crate::Error::Database`].
    pub async fn hold_meeting(&self, meeting: MeetingId) -> Result<MeetingHold> {
        let mut transaction = self.pool.begin().await?;
        // NO KEY UPDATE still blocks the chain's FOR UPDATE, but not the foreign-key check of
        // the holder's own note writes, which would deadlock on a FOR UPDATE.
        let revision = sqlx::query_scalar!(
            "SELECT input_revision FROM meetings WHERE id = $1 FOR NO KEY UPDATE",
            meeting.as_uuid()
        )
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(Error::MeetingNotFound(meeting))?;
        let revision = InputRevision::from_i64(revision);
        Ok(MeetingHold {
            transaction,
            revision,
        })
    }
}
