//! Titles a meeting gets after capture: a generated one for an untitled call, or the owner's.

use lifefs_core::MeetingId;
use uuid::Uuid;

use crate::{Result, Store};

/// What a generated title did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedTitleOutcome {
    Stored,
    /// The meeting has a title already. Nothing changed.
    KeptExisting,
}

impl Store {
    /// Meetings with no title and a kept transcript, newest first, at most `limit`.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn untitled_meetings(&self, limit: u32) -> Result<Vec<MeetingId>> {
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT meetings.id
             FROM meetings
             JOIN meeting_transcripts AS transcript
               ON transcript.meeting_id = meetings.id
              AND transcript.input_revision = meetings.input_revision
              AND transcript.verdict = 'kept'
             WHERE meetings.title IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM meeting_deletions WHERE meeting_deletions.meeting_id = meetings.id
               )
             ORDER BY meetings.started_at DESC, meetings.id DESC
             LIMIT $1",
        )
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        Ok(ids.into_iter().map(MeetingId::from_uuid).collect())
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
        // `title IS NULL` keeps a captured or owner title that arrived while the model ran.
        let updated = sqlx::query(
            "UPDATE meetings SET title = $2, title_source = 'generated'
             WHERE id = $1 AND title IS NULL",
        )
        .bind(id)
        .bind(title)
        .execute(&mut *transaction)
        .await?;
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
            Ok(GeneratedTitleOutcome::KeptExisting)
        } else {
            Err(crate::Error::MeetingNotFound(meeting))
        }
    }
}
