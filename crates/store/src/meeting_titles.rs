//! Titles a meeting gets after capture: a generated one for an untitled call, and the owner's.
//! A failed title call is tried again later, with a growing wait, up to [`MAX_TITLE_ATTEMPTS`].
//! The owner's titles are append-only in `meeting_title_edits`; the meeting's title is the newest.
//! A title stored after the note was rendered queues the render again, so the note shows it.

use lifefs_core::MeetingId;
use sqlx::{PgConnection, Row as _};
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
    /// [`crate::Error::MeetingNotFound`], [`crate::Error::Corrupt`] and a refused job transition
    /// from the render it queues again, [`crate::Error::Database`].
    pub async fn store_generated_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<GeneratedTitleOutcome> {
        let mut transaction = self.pool.begin().await?;
        let is_live = lock_live_meeting(&mut transaction, meeting).await?;
        // A meeting deleted while the model ran keeps no title: its purge would erase it.
        if !is_live {
            return Ok(GeneratedTitleOutcome::KeptExisting);
        }
        // `title IS NULL` keeps a captured or owner title that arrived while the model ran.
        let updated = sqlx::query!(
            "UPDATE meetings SET title = $2, title_source = 'generated'
             WHERE id = $1 AND title IS NULL",
            meeting.as_uuid(),
            title,
        )
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(GeneratedTitleOutcome::KeptExisting);
        }
        crate::meetings::index_title(&mut transaction, meeting.as_uuid(), title).await?;
        rerender_note_in(&mut transaction, meeting).await?;
        transaction.commit().await?;
        Ok(GeneratedTitleOutcome::Stored)
    }

    /// Appends the owner's title to the meeting's title edits and derives the meeting's title
    /// from the newest edit. No later step replaces it. Indexes it for search and ends the
    /// meeting's title retries. The newest title again changes nothing.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] and a refused job transition from the render it queues again,
    /// [`crate::Error::Database`].
    pub async fn store_user_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<UserTitleOutcome> {
        let mut transaction = self.pool.begin().await?;
        let is_live = match lock_live_meeting(&mut transaction, meeting).await {
            Ok(is_live) => is_live,
            Err(crate::Error::MeetingNotFound(_)) => false,
            Err(error) => return Err(error),
        };
        if !is_live {
            return Ok(UserTitleOutcome::NoMeeting);
        }
        let appended = sqlx::query!(
            "INSERT INTO meeting_title_edits (meeting_id, title)
             SELECT $1, $2
             WHERE (SELECT e.title FROM meeting_title_edits e
                    WHERE e.meeting_id = $1 ORDER BY e.id DESC LIMIT 1) IS DISTINCT FROM $2",
            meeting.as_uuid(),
            title,
        )
        .execute(&mut *transaction)
        .await?;
        if appended.rows_affected() > 0 {
            let derived = derive_user_title(&mut transaction, meeting).await?;
            end_title_retries_in(&mut transaction, meeting).await?;
            crate::meetings::index_title(&mut transaction, meeting.as_uuid(), &derived).await?;
            rerender_note_in(&mut transaction, meeting).await?;
        }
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
        let mut connection = self.pool.acquire().await?;
        end_title_retries_in(&mut connection, meeting).await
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

/// Locks the meeting row, then reads its deletion in a later statement. A deletion that
/// committed while this transaction waited for the lock is visible to that statement, and one
/// still to come waits for this transaction.
async fn lock_live_meeting(connection: &mut PgConnection, meeting: MeetingId) -> Result<bool> {
    sqlx::query_scalar!(
        "SELECT id FROM meetings WHERE id = $1 FOR UPDATE",
        meeting.as_uuid()
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(crate::Error::MeetingNotFound(meeting))?;
    let is_deleted = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1) AS "is_deleted!""#,
        meeting.as_uuid()
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(!is_deleted)
}

/// Sets the meeting's title from its newest title edit and returns it. The edits are the one
/// source of an owner title: any code that writes a meeting's title again calls this.
async fn derive_user_title(connection: &mut PgConnection, meeting: MeetingId) -> Result<String> {
    let title = sqlx::query_scalar!(
        "UPDATE meetings m SET title = e.title, title_source = 'user'
         FROM (SELECT title FROM meeting_title_edits
               WHERE meeting_id = $1 ORDER BY id DESC LIMIT 1) e
         WHERE m.id = $1
         RETURNING e.title",
        meeting.as_uuid()
    )
    .fetch_one(connection)
    .await?;
    Ok(title)
}

async fn end_title_retries_in(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    sqlx::query!(
        "DELETE FROM meeting_title_retries WHERE meeting_id = $1",
        meeting.as_uuid()
    )
    .execute(connection)
    .await?;
    Ok(())
}
