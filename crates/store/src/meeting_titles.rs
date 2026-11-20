//! Titles a meeting gets after capture: a generated one for an untitled call. A
//! failed title call is tried again later, with a growing wait, up to [`MAX_TITLE_ATTEMPTS`].

use jiff::{SignedDuration, Timestamp};
use lifefs_core::MeetingId;
use sqlx::Row as _;
use uuid::Uuid;

use crate::library::MeetingTitleSource;
use crate::{Result, Store, clock};

/// Title calls one meeting gets before the sweep stops trying.
const MAX_TITLE_ATTEMPTS: u32 = 5;

/// The wait after the first failure; it doubles after each later one.
const FIRST_RETRY_WAIT_MINS: i64 = 30;

/// What a generated title did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedTitleOutcome {
    Stored,
    /// The meeting has a title already. Nothing changed.
    KeptExisting,
}

/// A meeting's title and who gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingTitle {
    pub text: String,
    pub source: MeetingTitleSource,
}

/// When the next title call may run after `failed_attempts` failures in a row.
fn title_retry_after(failed_attempts: u32, failed_at: Timestamp) -> Timestamp {
    let doublings = failed_attempts.saturating_sub(1).min(MAX_TITLE_ATTEMPTS);
    let wait_mins = FIRST_RETRY_WAIT_MINS << doublings;
    failed_at
        .checked_add(SignedDuration::from_mins(wait_mins))
        .unwrap_or(Timestamp::MAX)
}

impl Store {
    /// The meeting's title, `None` when it has none or is deleted.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored source outside the set, [`crate::Error::Database`].
    pub async fn meeting_title(&self, meeting: MeetingId) -> Result<Option<MeetingTitle>> {
        let row = sqlx::query(
            "SELECT title, title_source FROM meetings
             WHERE id = $1 AND title IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)",
        )
        .bind(meeting.as_uuid())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let source: String = row.try_get("title_source")?;
            Ok(MeetingTitle {
                text: row.try_get("title")?,
                source: MeetingTitleSource::parse(&source)?,
            })
        })
        .transpose()
    }

    /// Stores a generated title on a meeting that has none, and indexes it for search. Either
    /// outcome ends the meeting's title retries.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`], [`crate::Error::Database`].
    pub async fn store_generated_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<GeneratedTitleOutcome> {
        let id = meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        // `title IS NULL` keeps a captured or owner title that arrived while the model ran. A
        // meeting deleted while the model ran keeps no title: its purge would erase it.
        let updated = sqlx::query(
            "UPDATE meetings SET title = $2, title_source = 'generated'
             WHERE id = $1 AND title IS NULL
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)",
        )
        .bind(id)
        .bind(title)
        .execute(&mut *transaction)
        .await?;
        end_retries(&mut transaction, id).await?;
        if updated.rows_affected() > 0 {
            crate::meetings::index_title(&mut transaction, id, title).await?;
            transaction.commit().await?;
            return Ok(GeneratedTitleOutcome::Stored);
        }
        let is_known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM meetings WHERE id = $1)")
                .bind(id)
                .fetch_one(&mut *transaction)
                .await?;
        if is_known {
            transaction.commit().await?;
            Ok(GeneratedTitleOutcome::KeptExisting)
        } else {
            Err(crate::Error::MeetingNotFound(meeting))
        }
    }

    /// Counts a failed title call and sets when the next may run. Returns the failures so far.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored count below 1, [`crate::Error::Database`].
    pub async fn record_title_failure(&self, meeting: MeetingId) -> Result<u32> {
        let mut transaction = self.pool.begin().await?;
        let failed_attempts: i32 = sqlx::query_scalar(
            "INSERT INTO meeting_title_retries (meeting_id, failed_attempts, retry_after)
             VALUES ($1, 1, now())
             ON CONFLICT (meeting_id) DO UPDATE
               SET failed_attempts = meeting_title_retries.failed_attempts + 1
             RETURNING failed_attempts",
        )
        .bind(meeting.as_uuid())
        .fetch_one(&mut *transaction)
        .await?;
        let failed_attempts =
            u32::try_from(failed_attempts).map_err(|_| crate::Error::Corrupt {
                field: "failed_attempts",
            })?;
        let now = clock::now(&mut transaction).await?;
        sqlx::query("UPDATE meeting_title_retries SET retry_after = $2 WHERE meeting_id = $1")
            .bind(meeting.as_uuid())
            .bind(clock::to_db(
                title_retry_after(failed_attempts, now),
                "retry_after",
            )?)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(failed_attempts)
    }

    /// Ends the meeting's title retries: the title step finished with no fault.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn end_title_retries(&self, meeting: MeetingId) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        end_retries(&mut connection, meeting.as_uuid()).await
    }

    /// Untitled meetings whose failed title call may run again now, oldest due first.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn titles_due_for_retry(&self, limit: u32) -> Result<Vec<MeetingId>> {
        let meetings: Vec<Uuid> = sqlx::query_scalar(
            "SELECT r.meeting_id FROM meeting_title_retries r
             JOIN meetings m ON m.id = r.meeting_id
             WHERE r.retry_after <= now() AND r.failed_attempts < $2 AND m.title IS NULL
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
             ORDER BY r.retry_after, r.meeting_id
             LIMIT $1",
        )
        .bind(i64::from(limit))
        .bind(i64::from(MAX_TITLE_ATTEMPTS))
        .fetch_all(&self.pool)
        .await?;
        Ok(meetings.into_iter().map(MeetingId::from_uuid).collect())
    }
}

async fn end_retries(connection: &mut sqlx::PgConnection, meeting: Uuid) -> Result<()> {
    sqlx::query("DELETE FROM meeting_title_retries WHERE meeting_id = $1")
        .bind(meeting)
        .execute(connection)
        .await?;
    Ok(())
}
