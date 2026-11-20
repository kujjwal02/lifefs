//! Titles a meeting gets after capture: a generated one for an untitled call, and the owner's.
//! A failed title call is tried again later, with a growing wait, up to [`MAX_TITLE_ATTEMPTS`].
//! A title stored after the note was rendered queues the render again, so the note shows it.

use lifefs_core::MeetingId;
use sqlx::Row as _;
use uuid::Uuid;

use crate::library::MeetingTitleSource;
use crate::meeting_pipeline::rerender_note_in;
use crate::{Result, Store};

/// Title calls one meeting gets before the sweep stops trying.
const MAX_TITLE_ATTEMPTS: i32 = 5;

/// The wait after the first failure; it doubles after each later one.
const FIRST_RETRY_WAIT_MINS: i32 = 30;

/// The wait stops doubling after this many failures: 30 minutes becomes at most 8 hours.
const MAX_WAIT_DOUBLINGS: i32 = 4;

/// What a generated title did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedTitleOutcome {
    Stored,
    /// The meeting has a title already. Nothing changed.
    KeptExisting,
}

/// What the owner's title did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserTitleOutcome {
    Stored,
    /// The meeting is unknown or deleted. Nothing changed.
    NoMeeting,
}

/// What a counted title failure means for the meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleFailure {
    /// The sweep tries the meeting again after the wait.
    RetryLater,
    /// That was the last try. The meeting stays untitled until the owner names it.
    GaveUp,
}

/// A meeting's title and who gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingTitle {
    pub text: String,
    pub source: MeetingTitleSource,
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

    /// Stores a generated title on a meeting that has none, and indexes it for search.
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
        if updated.rows_affected() > 0 {
            crate::meetings::index_title(&mut transaction, id, title).await?;
            rerender_note_in(&mut transaction, meeting).await?;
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

    /// Stores the owner's title, which no later step replaces, indexes it for search and ends
    /// the meeting's title retries.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn store_user_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<UserTitleOutcome> {
        let id = meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        let updated = sqlx::query!(
            "UPDATE meetings SET title = $2, title_source = 'user'
             WHERE id = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)",
            id,
            title,
        )
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(UserTitleOutcome::NoMeeting);
        }
        sqlx::query!(
            "DELETE FROM meeting_title_retries WHERE meeting_id = $1",
            id
        )
        .execute(&mut *transaction)
        .await?;
        crate::meetings::index_title(&mut transaction, id, title).await?;
        rerender_note_in(&mut transaction, meeting).await?;
        transaction.commit().await?;
        Ok(UserTitleOutcome::Stored)
    }

    /// Counts a failed title call and sets when the next may run.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_title_failure(&self, meeting: MeetingId) -> Result<TitleFailure> {
        // After n failures the wait is the first wait doubled n - 1 times, up to the cap.
        let failed_attempts: i32 = sqlx::query_scalar(
            "INSERT INTO meeting_title_retries AS r (meeting_id, failed_attempts, retry_after)
             VALUES ($1, 1, now() + make_interval(mins => $2))
             ON CONFLICT (meeting_id) DO UPDATE
               SET failed_attempts = r.failed_attempts + 1,
                   retry_after = now() + make_interval(
                     mins => ($2 * power(2, least(r.failed_attempts, $3)))::integer)
             RETURNING failed_attempts",
        )
        .bind(meeting.as_uuid())
        .bind(FIRST_RETRY_WAIT_MINS)
        .bind(MAX_WAIT_DOUBLINGS)
        .fetch_one(&self.pool)
        .await?;
        Ok(if failed_attempts >= MAX_TITLE_ATTEMPTS {
            TitleFailure::GaveUp
        } else {
            TitleFailure::RetryLater
        })
    }

    /// Ends the meeting's title retries: the title step finished with no fault.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn end_title_retries(&self, meeting: MeetingId) -> Result<()> {
        sqlx::query("DELETE FROM meeting_title_retries WHERE meeting_id = $1")
            .bind(meeting.as_uuid())
            .execute(&self.pool)
            .await?;
        Ok(())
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
        .bind(MAX_TITLE_ATTEMPTS)
        .fetch_all(&self.pool)
        .await?;
        Ok(meetings.into_iter().map(MeetingId::from_uuid).collect())
    }
}
