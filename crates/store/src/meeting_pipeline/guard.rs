//! A hold on one meeting row for a writer outside the job chain.

use std::time::Duration;

use lifefs_core::{InputRevision, MeetingId};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::{Error, Result, Store};

/// One reprocess run's claim on its meeting. The run claims it before its model call, so a
/// second run on the meeting, and the transcript-only queue, see the meeting as taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReprocessRun(Uuid);

impl ReprocessRun {
    #[must_use]
    pub fn start() -> Self {
        Self(Uuid::new_v4())
    }
}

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
        pending_job_count(&mut self.transaction, meeting).await
    }

    /// Whether the newest note write on the held revision is a render the owner's edits
    /// refused: the one state in which "Overwrite my edits" may replace the note (decision 141).
    /// Read under the hold, so no render can write between this check and the holder's write.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn is_newest_write_refused_for_edits(&mut self, meeting: MeetingId) -> Result<bool> {
        let is_refused = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                 SELECT 1 FROM (
                   SELECT outcome FROM note_writes
                   WHERE meeting_id = $1 AND input_revision = $2
                   ORDER BY id DESC LIMIT 1
                 ) AS newest
                 WHERE newest.outcome = 'refused_for_edits'
               ) AS "is_refused!""#,
            meeting.as_uuid(),
            self.revision.as_i64(),
        )
        .fetch_one(&mut *self.transaction)
        .await?;
        Ok(is_refused)
    }

    /// Claims the meeting for `run` until `lease` from now, or renews the claim `run` holds.
    /// Returns `false` while another run's claim has not lapsed.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn claim_reprocess(
        &mut self,
        meeting: MeetingId,
        run: ReprocessRun,
        lease: Duration,
    ) -> Result<bool> {
        let claimed = sqlx::query_scalar!(
            "INSERT INTO meeting_reprocess_runs (meeting_id, run_id, leased_until)
             VALUES ($1, $2, now() + make_interval(secs => $3))
             ON CONFLICT (meeting_id) DO UPDATE
               SET run_id = EXCLUDED.run_id, leased_until = EXCLUDED.leased_until
               WHERE meeting_reprocess_runs.run_id = EXCLUDED.run_id
                  OR meeting_reprocess_runs.leased_until < now()
             RETURNING meeting_id",
            meeting.as_uuid(),
            run.0,
            lease.as_secs_f64(),
        )
        .fetch_optional(&mut *self.transaction)
        .await?;
        Ok(claimed.is_some())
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
    /// Ends `run`'s claim on the meeting. A run that never claimed it deletes nothing.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn end_reprocess(&self, meeting: MeetingId, run: ReprocessRun) -> Result<()> {
        sqlx::query!(
            "DELETE FROM meeting_reprocess_runs WHERE meeting_id = $1 AND run_id = $2",
            meeting.as_uuid(),
            run.0,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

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

/// Jobs of the meeting that are queued, leased or waiting to retry, on any revision: the one
/// rule for "the meeting's pipeline is still running".
///
/// # Errors
/// [`crate::Error::Database`].
pub(crate) async fn pending_job_count(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<u64> {
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM jobs
               WHERE meeting_id = $1 AND state IN ('queued', 'leased', 'waiting_retry')"#,
        meeting.as_uuid(),
    )
    .fetch_one(connection)
    .await?;
    Ok(u64::try_from(count).unwrap_or(0))
}
