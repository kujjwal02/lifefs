//! The meeting library: the list, one meeting, its delete, the undo and the purge (decision
//! 65). Every read hides a deleted meeting. Transcript pages are in [`crate::transcript_pages`].

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::{CallId, CallMedia, MeetingId, SourceKind};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

mod delete;
mod due;
mod erase;
mod erase_derived;
mod erasure;
mod imported_media;
mod late;
mod stray_stems;

pub use delete::{MeetingDeletion, MeetingRestoreOutcome};
pub use due::{DueMeetingPurge, MeetingPurgeStep, StepWait};
pub use erase::{ContentErasure, MediaGone, MeetingPurge};
pub use imported_media::{
    ImportedDriveCopy, ImportedFile, ImportedFileKind, ImportedMedia, ImportedPlace,
    ImportedRecording,
};
pub(crate) use late::{cover_moved_call_audio, cover_new_input};
pub use stray_stems::StrayStemsErase;

/// Who gave a meeting its title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingTitleSource {
    /// The source or the calendar event.
    Captured,
    /// A model wrote it for an untitled call.
    Generated,
    /// The owner typed it. No later step replaces it.
    User,
}

impl MeetingTitleSource {
    pub(crate) fn parse(stored: &str) -> Result<Self> {
        match stored {
            "captured" => Ok(Self::Captured),
            "generated" => Ok(Self::Generated),
            "user" => Ok(Self::User),
            _ => Err(Error::Corrupt {
                field: "title_source",
            }),
        }
    }
}

/// Which meetings a list call returns, newest first.
#[derive(Debug, Clone)]
pub struct MeetingListQuery {
    /// Keeps meetings whose title holds this text, any case. `None` keeps all.
    pub title_text: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

/// The media files of the call behind a meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingMedia {
    /// No media row: a call whose finalize has not reported, or an imported meeting whose media
    /// index lists no playable file.
    Untracked,
    Tracked(CallMedia),
    /// An imported meeting's recording, from the import's media index.
    Imported(ImportedMedia),
}

#[derive(Debug, Clone)]
pub struct MeetingSummary {
    pub id: MeetingId,
    pub source_kind: SourceKind,
    pub title: Option<String>,
    pub title_source: MeetingTitleSource,
    pub started_at: Timestamp,
    /// `None` until a transcript exists.
    pub duration_ms: Option<u64>,
    pub segment_count: Option<u32>,
    /// The newest note revision, `None` when the note has none stored.
    pub note_revision: Option<u32>,
    /// The call a captured meeting came from. `None` for an imported meeting.
    pub call: Option<CallId>,
    /// Names the call app showed, then calendar invitees it did not show.
    pub attendee_names: Vec<String>,
    pub media: MeetingMedia,
    /// The name of the call's folder on the Mac. `None` for a call whose finalize line did not
    /// carry it, and for an imported meeting with no recording.
    pub call_folder: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MeetingListPage {
    pub meetings: Vec<MeetingSummary>,
    /// Meetings that match the query, over every page.
    pub total_count: u64,
}

#[derive(Debug, Clone)]
pub struct MeetingDetail {
    pub summary: MeetingSummary,
    /// The same names as `summary.attendee_names`.
    pub attendee_names: Vec<String>,
    /// The note file lifefs wrote, when one exists.
    pub note_path: Option<String>,
    /// The same state as `summary.media`.
    pub media: MeetingMedia,
    /// Jobs of the meeting still queued, leased or waiting to retry.
    pub pending_job_count: u64,
}

/// One meeting row as the library reads it. Every query that fills it leaves deleted meetings
/// out, so no read can show one.
struct SummaryRow {
    id: Uuid,
    source_kind: String,
    title: Option<String>,
    title_source: String,
    started_at: OffsetDateTime,
    duration_ms: Option<i64>,
    segment_count: Option<i32>,
    note_revision: Option<i32>,
    call_id: Option<Uuid>,
    shown_names: Vec<String>,
    invited_names: Vec<String>,
}

impl Store {
    /// Lists meetings, newest first. The page and its count read one snapshot, so the count
    /// matches the pages under a concurrent write.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn list_meetings(&self, query: &MeetingListQuery) -> Result<MeetingListPage> {
        let pattern = query.title_text.as_deref().map(contains_pattern);
        let mut transaction = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await?;
        let rows = summary_rows(
            &mut transaction,
            pattern.as_deref(),
            None,
            i64::from(query.limit),
            i64::from(query.offset),
        )
        .await?;
        let mut meetings = rows.into_iter().map(summary).collect::<Result<Vec<_>>>()?;
        add_media(&mut transaction, &mut meetings).await?;
        imported_media::add_imported_media(&mut transaction, &mut meetings).await?;
        let total_count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "total_count!" FROM meetings m
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
               AND ($1::text IS NULL OR m.title ILIKE $1 ESCAPE '\')"#,
            pattern.as_deref(),
        )
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(MeetingListPage {
            meetings,
            total_count: u64::try_from(total_count).unwrap_or(0),
        })
    }

    /// One meeting, `None` when it is unknown or deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn meeting_detail(&self, meeting: MeetingId) -> Result<Option<MeetingDetail>> {
        let mut connection = self.pool.acquire().await?;
        let Some(row) = summary_rows(&mut connection, None, Some(meeting.as_uuid()), 1, 0)
            .await?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let mut summaries = vec![summary(row)?];
        add_media(&mut connection, &mut summaries).await?;
        imported_media::add_imported_media(&mut connection, &mut summaries).await?;
        let Some(summary) = summaries.pop() else {
            return Ok(None);
        };
        let note_path = sqlx::query_scalar!(
            "SELECT note_path FROM note_projections WHERE meeting_id = $1",
            meeting.as_uuid(),
        )
        .fetch_optional(&mut *connection)
        .await?;
        let pending_job_count =
            crate::meeting_pipeline::pending_job_count(&mut connection, meeting).await?;
        Ok(Some(MeetingDetail {
            pending_job_count,
            attendee_names: summary.attendee_names.clone(),
            media: summary.media,
            summary,
            note_path,
        }))
    }

    /// The meeting of the call whose folder on the Mac has this name: the newest one when a
    /// folder name repeats. `None` when no finalized call or imported meeting carries the name.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn meeting_of_call_folder(
        &self,
        folder: &lifefs_core::CallFolderName,
    ) -> Result<Option<MeetingId>> {
        // An imported meeting's stream key is mc's call folder name, which no lifefs folder repeats.
        let meeting = sqlx::query_scalar!(
            r#"SELECT found.id AS "id!" FROM (
                 SELECT m.id, cm.media_at AS at FROM call_media cm
                 JOIN meetings m ON m.stream_key = cm.call_id::text
                 WHERE cm.call_folder = $1
                 UNION ALL
                 SELECT m.id, m.started_at AS at FROM meetings m
                 JOIN legacy_mc_meetings l ON l.meeting_id = m.id
                 WHERE m.stream_key = $1
               ) found
               WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = found.id)
               ORDER BY found.at DESC LIMIT 1"#,
            folder.as_str(),
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(meeting.map(MeetingId::from_uuid))
    }
}

/// An `ILIKE` pattern that matches titles holding `text`. A `%`, `_` or backslash in the text
/// matches itself, not any text.
fn contains_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for character in text.chars() {
        if matches!(character, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

fn summary(row: SummaryRow) -> Result<MeetingSummary> {
    let mut attendee_names = row.shown_names;
    for name in row.invited_names {
        if !attendee_names.contains(&name) {
            attendee_names.push(name);
        }
    }
    Ok(MeetingSummary {
        id: MeetingId::from_uuid(row.id),
        source_kind: row.source_kind.parse::<SourceKind>()?,
        title: row.title,
        title_source: MeetingTitleSource::parse(&row.title_source)?,
        started_at: clock::from_db(row.started_at, "started_at")?,
        duration_ms: row.duration_ms.and_then(|ms| u64::try_from(ms).ok()),
        segment_count: row
            .segment_count
            .and_then(|count| u32::try_from(count).ok()),
        note_revision: row
            .note_revision
            .and_then(|revision| u32::try_from(revision).ok()),
        call: row.call_id.map(CallId::from_uuid),
        attendee_names,
        // `add_media` fills it in one query for the page.
        media: MeetingMedia::Untracked,
        call_folder: None,
    })
}

/// The summary rows of the meetings not deleted, newest first: those whose title matches
/// `pattern`, or the one `meeting`. The list and the detail share it so a filter such as the
/// deletion guard reaches both.
async fn summary_rows(
    connection: &mut PgConnection,
    pattern: Option<&str>,
    meeting: Option<Uuid>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SummaryRow>> {
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    Ok(sqlx::query_as!(
        SummaryRow,
        r#"SELECT m.id, m.source_kind, m.title, m.title_source, m.started_at,
                t.duration_ms AS "duration_ms?", t.segment_count AS "segment_count?",
                (SELECT max(r.revision) FROM note_revisions r WHERE r.meeting_id = m.id)
                  AS "note_revision?",
                (SELECT c.id FROM calls c WHERE c.id::text = m.stream_key) AS "call_id?",
                ARRAY(SELECT shown.name
                      FROM jsonb_array_elements_text(t.attendee_names)
                        WITH ORDINALITY AS shown (name, position)
                      ORDER BY shown.position) AS "shown_names!",
                ARRAY(SELECT invited.name
                      FROM meeting_calendar_matches matched
                      CROSS JOIN LATERAL jsonb_array_elements_text(matched.invited_names)
                        WITH ORDINALITY AS invited (name, position)
                      WHERE matched.meeting_id = m.id
                        AND matched.input_revision = m.input_revision
                        AND invited.name IS NOT NULL
                      ORDER BY invited.position) AS "invited_names!"
         FROM meetings m
         LEFT JOIN meeting_transcripts t
           ON t.meeting_id = m.id AND t.input_revision = m.input_revision
         WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
           AND ($1::text IS NULL OR m.title ILIKE $1 ESCAPE '\')
           AND ($2::uuid IS NULL OR m.id = $2)
         ORDER BY m.started_at DESC, m.id LIMIT $3 OFFSET $4"#,
        pattern,
        meeting,
        limit,
        offset,
    )
    .fetch_all(connection)
    .await?)
}

/// Sets the media state of each meeting that came from a call, in one query for the page.
async fn add_media(connection: &mut PgConnection, meetings: &mut [MeetingSummary]) -> Result<()> {
    let calls: Vec<Uuid> = meetings
        .iter()
        .filter_map(|meeting| meeting.call.map(CallId::as_uuid))
        .collect();
    if calls.is_empty() {
        return Ok(());
    }
    let rows = sqlx::query!(
        "SELECT call_id, state, call_folder FROM call_media WHERE call_id = ANY($1)",
        &calls,
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut states = BTreeMap::new();
    for row in rows {
        states.insert(
            row.call_id,
            (row.state.parse::<CallMedia>()?, row.call_folder),
        );
    }
    for meeting in meetings {
        let record = meeting.call.and_then(|call| states.get(&call.as_uuid()));
        if let Some((state, call_folder)) = record {
            meeting.media = MeetingMedia::Tracked(*state);
            meeting.call_folder.clone_from(call_folder);
        }
    }
    Ok(())
}
