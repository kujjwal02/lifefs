//! Layer 2 meetings. A meeting is keyed by its source and stream, so an import run twice adds
//! nothing.

use jiff::Timestamp;
use lifefs_core::{ClosedSet, InputRevision, MeetingId, PipelineVersion, SourceKind};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::observations::check_key;
use crate::{Recorded, Result, Store, clock};

#[derive(Debug, Clone)]
pub struct NewMeeting {
    pub source_kind: SourceKind,
    /// The stream whose observations feed the meeting, such as a call's log stem.
    pub stream_key: String,
    /// `None` when the source gave none. An untitled meeting has no title search hit.
    pub title: Option<String>,
    pub started_at: Timestamp,
    pub input_revision: InputRevision,
    pub pipeline_version: PipelineVersion,
}

impl Store {
    /// Records a meeting and indexes its title for search. An existing meeting with the same
    /// source and stream is returned unchanged.
    ///
    /// # Errors
    /// Returns [`crate::Error::Invalid`] for an empty or over-long stream key, and
    /// [`crate::Error::Database`] when the write fails.
    pub async fn add_meeting(&self, new: &NewMeeting) -> Result<Recorded<MeetingId>> {
        check_key(&new.stream_key, "stream_key")?;
        let source = new.source_kind.as_str();
        let started_at = clock::to_db(new.started_at, "started_at")?;
        let mut transaction = self.pool.begin().await?;
        let inserted = sqlx::query_scalar!(
            "INSERT INTO meetings (id, source_kind, source_id, stream_key, title, started_at,
                                   input_revision, pipeline_version)
             VALUES ($1, $2, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (source_id, stream_key) DO NOTHING
             RETURNING id",
            MeetingId::mint().as_uuid(),
            source,
            new.stream_key,
            new.title.as_deref(),
            started_at,
            new.input_revision.as_i64(),
            new.pipeline_version.as_str(),
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let recorded = if let Some(id) = inserted {
            if let Some(title) = &new.title {
                index_title(&mut transaction, id, title).await?;
            }
            Recorded::Inserted(MeetingId::from_uuid(id))
        } else {
            Recorded::Existing(existing(&mut transaction, source, &new.stream_key).await?)
        };
        transaction.commit().await?;
        Ok(recorded)
    }
}

async fn existing(
    connection: &mut PgConnection,
    source: &str,
    stream_key: &str,
) -> Result<MeetingId> {
    let id = sqlx::query_scalar!(
        "SELECT id FROM meetings WHERE source_id = $1 AND stream_key = $2",
        source,
        stream_key,
    )
    .fetch_one(connection)
    .await?;
    Ok(MeetingId::from_uuid(id))
}

/// Indexes the meeting's title for search, or replaces its entry when the title changed. A
/// deleted meeting gets no entry: a purge would have nothing to drop, and a title step or a
/// rerun that finishes after the delete must not bring the title back.
pub(crate) async fn index_title(
    connection: &mut PgConnection,
    id: Uuid,
    title: &str,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO search_documents (field, meeting_id, body)
         SELECT 'title', $1, $2
         WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)
         ON CONFLICT (meeting_id) DO UPDATE SET body = EXCLUDED.body
         WHERE search_documents.body IS DISTINCT FROM EXCLUDED.body",
        id,
        title,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The owner's mark for speech-to-text in every window of a meeting's call (decision 121).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechMark {
    Marked { at: jiff::Timestamp },
    Unmarked,
}

impl Store {
    /// Marks the meeting's call for speech-to-text in every window (decision 121). A meeting
    /// marked before keeps its first time.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`] or [`crate::Error::Database`].
    pub async fn mark_speech_forced(&self, meeting: MeetingId) -> Result<()> {
        let marked = sqlx::query!(
            "INSERT INTO meeting_speech_marks (meeting_id)
             SELECT id FROM meetings WHERE id = $1
             ON CONFLICT (meeting_id) DO NOTHING",
            meeting.as_uuid(),
        )
        .execute(&self.pool)
        .await?;
        if marked.rows_affected() == 0 {
            // No row: the meeting was marked before, or there is no such meeting, which the
            // read reports.
            self.speech_mark(meeting).await?;
        }
        Ok(())
    }

    /// The owner's speech mark on the meeting.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`] or [`crate::Error::Database`].
    pub async fn speech_mark(&self, meeting: MeetingId) -> Result<SpeechMark> {
        let row = sqlx::query_scalar!(
            "SELECT s.marked_at AS \"marked_at?\"
             FROM meetings m LEFT JOIN meeting_speech_marks s ON s.meeting_id = m.id
             WHERE m.id = $1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some(Some(at)) => Ok(SpeechMark::Marked {
                at: crate::clock::from_db(at, "marked_at")?,
            }),
            Some(None) => Ok(SpeechMark::Unmarked),
            None => Err(crate::Error::MeetingNotFound(meeting)),
        }
    }
}
