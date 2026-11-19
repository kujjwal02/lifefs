//! The meeting library: the list, one meeting, its transcript pages and its deletion. Every read
//! hides a deleted meeting.

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::{CallId, CallMedia, MeetingId, Segment, SourceKind};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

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
    fn parse(stored: &str) -> Result<Self> {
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
    /// No media row: an imported meeting, or a call whose finalize has not reported.
    Untracked,
    Tracked(CallMedia),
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
    /// The name of the call's folder on the Mac. `None` for an imported meeting, and for a call
    /// whose finalize line did not carry it.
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
}

/// One transcript segment. `seq` is its index in the meeting's current transcript, from 0.
#[derive(Debug, Clone)]
pub struct TranscriptLine {
    pub seq: u32,
    pub speaker: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptPage {
    pub lines: Vec<TranscriptLine>,
    /// Lines in the whole transcript.
    pub total_lines: u32,
}

/// What a delete request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingDeletion {
    Deleted,
    /// The call behind the meeting has not ended. Nothing changed.
    RefusedLive,
}

/// The summary columns of every meeting the library shows. A deleted meeting is left out here, so
/// no read can show one.
macro_rules! summary_select {
    ($filter:literal) => {
        concat!(
            "SELECT m.id, m.source_kind, m.title, m.title_source, m.started_at, m.stream_key,
                    t.duration_ms, t.segment_count,
                    (SELECT max(r.revision) FROM note_revisions r WHERE r.meeting_id = m.id)
                      AS note_revision,
                    (SELECT c.id FROM calls c WHERE c.id::text = m.stream_key) AS call_id,
                    ARRAY(SELECT shown.attendee ->> 'name'
                          FROM jsonb_array_elements(t.transcript -> 'attendees')
                            WITH ORDINALITY AS shown (attendee, position)
                          WHERE shown.attendee ->> 'name' IS NOT NULL
                          ORDER BY shown.position) AS shown_names,
                    ARRAY(SELECT invited.name
                          FROM meeting_calendar_matches matched
                          CROSS JOIN LATERAL jsonb_array_elements_text(matched.invited_names)
                            WITH ORDINALITY AS invited (name, position)
                          WHERE matched.meeting_id = m.id
                            AND matched.input_revision = m.input_revision
                          ORDER BY invited.position) AS invited_names
             FROM meetings m
             LEFT JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id) ",
            $filter
        )
    };
}

impl Store {
    /// Lists meetings, newest first.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn list_meetings(&self, query: &MeetingListQuery) -> Result<MeetingListPage> {
        let rows = sqlx::query(summary_select!(
            "AND ($1::text IS NULL OR m.title ILIKE '%' || $1 || '%')
             ORDER BY m.started_at DESC, m.id LIMIT $2 OFFSET $3"
        ))
        .bind(query.title_text.as_deref())
        .bind(i64::from(query.limit))
        .bind(i64::from(query.offset))
        .fetch_all(&self.pool)
        .await?;
        let mut meetings = rows.iter().map(summary).collect::<Result<Vec<_>>>()?;
        let mut connection = self.pool.acquire().await?;
        add_media(&mut connection, &mut meetings).await?;
        let total_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM meetings m
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
               AND ($1::text IS NULL OR m.title ILIKE '%' || $1 || '%')",
        )
        .bind(query.title_text.as_deref())
        .fetch_one(&mut *connection)
        .await?;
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
        let Some(row) = sqlx::query(summary_select!("AND m.id = $1"))
            .bind(meeting.as_uuid())
            .fetch_optional(&mut *connection)
            .await?
        else {
            return Ok(None);
        };
        let mut summaries = vec![summary(&row)?];
        add_media(&mut connection, &mut summaries).await?;
        let Some(summary) = summaries.pop() else {
            return Ok(None);
        };
        let note_path: Option<String> =
            sqlx::query_scalar("SELECT note_path FROM note_projections WHERE meeting_id = $1")
                .bind(meeting.as_uuid())
                .fetch_optional(&mut *connection)
                .await?;
        Ok(Some(MeetingDetail {
            attendee_names: summary.attendee_names.clone(),
            media: summary.media,
            summary,
            note_path,
        }))
    }

    /// The meeting of the call whose folder on the Mac has this name: the newest one when a
    /// folder name repeats. `None` when no finalized call carries the name.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn meeting_of_call_folder(
        &self,
        folder: &lifefs_core::CallFolderName,
    ) -> Result<Option<MeetingId>> {
        let meeting: Option<Uuid> = sqlx::query_scalar(
            "SELECT m.id FROM call_media cm
             JOIN meetings m ON m.stream_key = cm.call_id::text
             WHERE cm.call_folder = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
             ORDER BY cm.media_at DESC LIMIT 1",
        )
        .bind(folder.as_str())
        .fetch_optional(&self.pool)
        .await?;
        Ok(meeting.map(MeetingId::from_uuid))
    }

    /// Lines `offset..offset + limit` of the meeting's current transcript. `None` when the
    /// meeting is unknown or deleted; an empty page when it has no transcript yet.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_page(
        &self,
        meeting: MeetingId,
        offset: u32,
        limit: u32,
    ) -> Result<Option<TranscriptPage>> {
        let Some(row) = sqlx::query(
            "SELECT t.transcript -> 'segments' AS segments
             FROM meetings m
             LEFT JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
             WHERE m.id = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)",
        )
        .bind(meeting.as_uuid())
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let stored: Option<serde_json::Value> = row.try_get("segments")?;
        let segments: Vec<Segment> = match stored {
            Some(segments) => serde_json::from_value(segments)?,
            None => Vec::new(),
        };
        let total_lines = u32::try_from(segments.len()).unwrap_or(u32::MAX);
        let lines = segments
            .into_iter()
            .enumerate()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|(index, segment)| transcript_line(index, segment))
            .collect();
        Ok(Some(TranscriptPage { lines, total_lines }))
    }

    /// Whether transcript line `seq` exists, for a citation check.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_line_exists(&self, meeting: MeetingId, seq: u32) -> Result<bool> {
        let page = self.transcript_page(meeting, seq, 1).await?;
        Ok(page.is_some_and(|page| !page.lines.is_empty()))
    }

    /// Hides the meeting from the library and drops its search entry. `None` when the meeting is
    /// unknown or already deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn delete_meeting(&self, meeting: MeetingId) -> Result<Option<MeetingDeletion>> {
        let id = meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        // The row lock makes two deletes of one meeting run one after the other.
        let Some(row) = sqlx::query(
            "SELECT m.stream_key FROM meetings m
             WHERE m.id = $1
               AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
             FOR UPDATE OF m",
        )
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await?
        else {
            return Ok(None);
        };
        let stream_key: String = row.try_get("stream_key")?;
        // A captured meeting's stream key is its call id (see `calls/end.rs`).
        let is_live: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM calls c WHERE c.id::text = $1 AND c.state <> 'ended')",
        )
        .bind(&stream_key)
        .fetch_one(&mut *transaction)
        .await?;
        if is_live {
            return Ok(Some(MeetingDeletion::RefusedLive));
        }
        sqlx::query("INSERT INTO meeting_deletions (meeting_id) VALUES ($1)")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        // Derived: a reindex rebuilds it, and a deleted meeting must not be a search hit.
        sqlx::query("DELETE FROM search_documents WHERE meeting_id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Some(MeetingDeletion::Deleted))
    }
}

fn summary(row: &PgRow) -> Result<MeetingSummary> {
    let source_kind: String = row.try_get("source_kind")?;
    let title_source: String = row.try_get("title_source")?;
    let started_at: OffsetDateTime = row.try_get("started_at")?;
    let duration_ms: Option<i64> = row.try_get("duration_ms")?;
    let segment_count: Option<i32> = row.try_get("segment_count")?;
    let note_revision: Option<i32> = row.try_get("note_revision")?;
    let call: Option<Uuid> = row.try_get("call_id")?;
    let mut attendee_names: Vec<String> = row.try_get("shown_names")?;
    let invited_names: Vec<String> = row.try_get("invited_names")?;
    for name in invited_names {
        if !attendee_names.contains(&name) {
            attendee_names.push(name);
        }
    }
    Ok(MeetingSummary {
        id: MeetingId::from_uuid(row.try_get("id")?),
        source_kind: source_kind.parse::<SourceKind>()?,
        title: row.try_get("title")?,
        title_source: MeetingTitleSource::parse(&title_source)?,
        started_at: clock::from_db(started_at, "started_at")?,
        duration_ms: duration_ms.and_then(|ms| u64::try_from(ms).ok()),
        segment_count: segment_count.and_then(|count| u32::try_from(count).ok()),
        note_revision: note_revision.and_then(|revision| u32::try_from(revision).ok()),
        call: call.map(CallId::from_uuid),
        attendee_names,
        // `add_media` fills it in one query for the page.
        media: MeetingMedia::Untracked,
        call_folder: None,
    })
}

/// Sets the media state of each meeting that came from a call. The `call_media` table arrives
/// with the media migration; a database without it has no tracked media.
async fn add_media(connection: &mut PgConnection, meetings: &mut [MeetingSummary]) -> Result<()> {
    let calls: Vec<Uuid> = meetings
        .iter()
        .filter_map(|meeting| meeting.call.map(|call| call.as_uuid()))
        .collect();
    if calls.is_empty() {
        return Ok(());
    }
    let has_table: bool = sqlx::query_scalar("SELECT to_regclass('call_media') IS NOT NULL")
        .fetch_one(&mut *connection)
        .await?;
    if !has_table {
        return Ok(());
    }
    let rows =
        sqlx::query("SELECT call_id, state, call_folder FROM call_media WHERE call_id = ANY($1)")
            .bind(&calls)
            .fetch_all(&mut *connection)
            .await?;
    let mut states = BTreeMap::new();
    for row in rows {
        let call: Uuid = row.try_get("call_id")?;
        let state: String = row.try_get("state")?;
        let call_folder: Option<String> = row.try_get("call_folder")?;
        states.insert(call, (state.parse::<CallMedia>()?, call_folder));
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

fn transcript_line(index: usize, segment: Segment) -> TranscriptLine {
    TranscriptLine {
        seq: u32::try_from(index).unwrap_or(u32::MAX),
        speaker: segment.speaker,
        start_ms: seconds_to_ms(segment.start_s),
        end_ms: seconds_to_ms(segment.end_s),
        text: segment.text,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0 and far below u64::MAX"
)]
fn seconds_to_ms(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}
