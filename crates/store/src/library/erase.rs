//! The purge of a deleted meeting (decision 65), 30 days after its delete. It erases the
//! meeting's derived content and the content of its observations, then waits for the media
//! module to erase the call's media.
//!
//! Observations are immutable except here and in `voice_redaction` (decision 58). The purge
//! keeps every observation row, its id, times and keys, so the call book, the journey and the
//! other calls of a shared Meet code still read their own lines. A Meet or huddle line becomes
//! `{"erased":true}`: only this meeting's input lists it, and its transcribe never runs again.
//! A call audio line stays a readable `CallAudioLine` without its words and voice vectors,
//! because every call of the same key reads every line of the key. The row's bytes, body and
//! hash change together, so the desktop's copy, sent again, is a conflict and is never applied.
//! `observation_erasures` records each rewritten line with a UTC time and no content.

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, ClosedSet as _, MeetingId, SourceKind};
use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, Row as _};
use time::OffsetDateTime;
use uuid::Uuid;

use super::delete::{locked_erasure, owned_call_audio, record_transition, refused};
use super::erasure::{self, ErasureRefusal, MeetingErasure, MeetingErasureEvent};
use crate::call_audio::read_body;
use crate::{Result, Store, calls, clock};

/// The body an erased Meet or huddle line keeps.
pub(super) const ERASED_BODY: &[u8] = br#"{"erased":true}"#;

/// The next thing the purge does for one deleted meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeetingPurgeStep {
    /// The undo window is over. Delete these files, then call [`Store::erase_meeting_content`].
    EraseContent {
        /// The note and the exports lifefs wrote, as absolute paths.
        files: Vec<String>,
        /// The notes meeting-capture wrote for an imported meeting, relative to its vault
        /// folder and `/`-separated.
        imported_notes: Vec<String>,
    },
    /// The content is erased. Ask the media module to erase the call's media, then call
    /// [`Store::mark_meeting_purged`].
    EraseMedia {
        /// `None` for a meeting that came from no call.
        call: Option<CallId>,
        /// When the content was erased: the media erase has been asked for since then.
        content_erased_at: Timestamp,
    },
}

/// Why the media of a purged meeting is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaGone {
    /// The media module erased every copy.
    Erased,
    /// The meeting came from no call, or its call has no media record.
    NoMedia,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueMeetingPurge {
    pub meeting: MeetingId,
    pub step: MeetingPurgeStep,
}

/// What [`Store::erase_meeting_content`] erased. Counts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentErasure {
    pub erased_observations: u64,
}

impl Store {
    /// The deleted meetings whose purge has a step to run now, oldest due first: at most
    /// `limit` whose content is due for erasure, then at most `limit` waiting for their media.
    /// Two lists, so meetings that wait on the media module never hold back a content erase.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored state outside the lifecycle,
    /// [`crate::Error::Database`].
    pub async fn due_meeting_purges(&self, limit: u32) -> Result<Vec<DueMeetingPurge>> {
        let mut connection = self.pool.acquire().await?;
        let mut rows = Vec::new();
        for due_state in [MeetingErasure::HIDDEN, MeetingErasure::CONTENT_ERASED] {
            rows.extend(
                sqlx::query(
                    "SELECT d.meeting_id, d.state, d.purge_after, d.content_erased_at, c.id AS call_id
                     FROM meeting_deletions d
                     JOIN meetings m ON m.id = d.meeting_id
                     LEFT JOIN calls c ON c.id::text = m.stream_key
                     WHERE d.state = $2 AND (d.state <> 'hidden' OR d.purge_after <= now())
                     ORDER BY d.purge_after, d.meeting_id
                     LIMIT $1",
                )
                .bind(i64::from(limit))
                .bind(due_state)
                .fetch_all(&mut *connection)
                .await?,
            );
        }
        let mut due = Vec::with_capacity(rows.len());
        for row in rows {
            let meeting = MeetingId::from_uuid(row.try_get("meeting_id")?);
            let state: String = row.try_get("state")?;
            let purge_after: OffsetDateTime = row.try_get("purge_after")?;
            let call: Option<Uuid> = row.try_get("call_id")?;
            let call = call.map(CallId::from_uuid);
            let content_erased_at: Option<OffsetDateTime> = row.try_get("content_erased_at")?;
            let step = match MeetingErasure::from_row(
                &state,
                clock::from_db(purge_after, "purge_after")?,
            )? {
                MeetingErasure::Hidden { .. } => MeetingPurgeStep::EraseContent {
                    files: written_files(&mut connection, meeting).await?,
                    imported_notes: imported_notes(&mut connection, meeting).await?,
                },
                MeetingErasure::ContentErased => MeetingPurgeStep::EraseMedia {
                    call,
                    // The table's check sets it in every state but `hidden`.
                    content_erased_at: clock::from_db(
                        content_erased_at.ok_or(crate::Error::Corrupt {
                            field: "content_erased_at",
                        })?,
                        "content_erased_at",
                    )?,
                },
                // The query selects neither.
                MeetingErasure::Shown | MeetingErasure::Purged => continue,
            };
            due.push(DueMeetingPurge { meeting, step });
        }
        Ok(due)
    }

    /// Erases the content of a deleted meeting whose undo window is over, in one transaction:
    /// its transcripts, extractions, calendar match, note revisions and corrections, note and
    /// export records, imported note records, search entries, titles, the call's speakers, job
    /// error texts and the content of its observations. The files on disk are the caller's to
    /// delete first.
    ///
    /// # Errors
    /// [`crate::Error::Invalid`] when the meeting is not deleted or its purge is not due,
    /// [`crate::Error::Corrupt`] for a stored call audio line that does not read,
    /// [`crate::Error::Json`], [`crate::Error::Database`]. On any error nothing is changed.
    pub async fn erase_meeting_content(&self, meeting: MeetingId) -> Result<ContentErasure> {
        let mut transaction = self.pool.begin().await?;
        // The call book lock keeps the ownership rule's answer fixed while lines are rewritten.
        calls::lock(&mut transaction).await?;
        let current = locked_erasure(&mut transaction, meeting)
            .await?
            .ok_or_else(|| refused(ErasureRefusal::NotDeleted))?;
        let now = clock::now(&mut transaction).await?;
        let erased =
            erasure::step(current, MeetingErasureEvent::ContentErased, now).map_err(refused)?;
        let erased_observations = erase_observations(&mut transaction, meeting).await?;
        erase_derived(&mut transaction, meeting).await?;
        sqlx::query(
            "UPDATE meeting_deletions SET state = $2, content_erased_at = now()
             WHERE meeting_id = $1",
        )
        .bind(meeting.as_uuid())
        .bind(erased.as_str())
        .execute(&mut *transaction)
        .await?;
        let event = MeetingErasureEvent::ContentErased;
        record_transition(&mut transaction, meeting, (current, erased), event).await?;
        transaction.commit().await?;
        Ok(ContentErasure {
            erased_observations,
        })
    }

    /// Records that the call's media is gone, or that the meeting has none.
    ///
    /// # Errors
    /// [`crate::Error::Invalid`] when the content is not erased yet,
    /// [`crate::Error::Database`].
    pub async fn mark_meeting_purged(&self, meeting: MeetingId, gone: MediaGone) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        let current = locked_erasure(&mut transaction, meeting)
            .await?
            .ok_or_else(|| refused(ErasureRefusal::NotDeleted))?;
        let now = clock::now(&mut transaction).await?;
        let event = match gone {
            MediaGone::Erased => MeetingErasureEvent::MediaErased,
            MediaGone::NoMedia => MeetingErasureEvent::NoMedia,
        };
        let purged = erasure::step(current, event, now).map_err(refused)?;
        if purged == current {
            return Ok(());
        }
        sqlx::query(
            "UPDATE meeting_deletions SET state = $2, purged_at = now() WHERE meeting_id = $1",
        )
        .bind(meeting.as_uuid())
        .bind(purged.as_str())
        .execute(&mut *transaction)
        .await?;
        record_transition(&mut transaction, meeting, (current, purged), event).await?;
        transaction.commit().await?;
        Ok(())
    }
}

/// The note file and the export files lifefs wrote for the meeting, as stored: absolute paths.
async fn written_files(connection: &mut PgConnection, meeting: MeetingId) -> Result<Vec<String>> {
    let files: Vec<String> = sqlx::query_scalar(
        "SELECT note_path FROM note_projections WHERE meeting_id = $1
         UNION SELECT file_path FROM projection_files WHERE meeting_id = $1",
    )
    .bind(meeting.as_uuid())
    .fetch_all(connection)
    .await?;
    Ok(files)
}

/// The notes meeting-capture wrote for an imported meeting, as the import stored them.
async fn imported_notes(connection: &mut PgConnection, meeting: MeetingId) -> Result<Vec<String>> {
    let notes: Vec<String> =
        sqlx::query_scalar("SELECT note_path FROM projections WHERE meeting_id = $1")
            .bind(meeting.as_uuid())
            .fetch_all(connection)
            .await?;
    Ok(notes)
}

/// Rewrites every observation of the meeting that still holds content, and drops their search
/// entries. Returns how many it rewrote.
async fn erase_observations(connection: &mut PgConnection, meeting: MeetingId) -> Result<u64> {
    let stream_key: String = sqlx::query_scalar("SELECT stream_key FROM meetings WHERE id = $1")
        .bind(meeting.as_uuid())
        .fetch_one(&mut *connection)
        .await?;
    let mut erased_bodies: BTreeMap<Uuid, Vec<u8>> = BTreeMap::new();
    let input_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT input.id FROM meeting_inputs
         CROSS JOIN LATERAL unnest(meeting_inputs.observation_ids) AS input (id)
         WHERE meeting_inputs.meeting_id = $1
         UNION SELECT observation_id FROM meeting_deletion_observations WHERE meeting_id = $1",
    )
    .bind(meeting.as_uuid())
    .fetch_all(&mut *connection)
    .await?;
    for (observation, raw) in owned_call_audio(connection, &stream_key).await? {
        if let Some(line) = without_content(read_body(&raw)?) {
            erased_bodies.insert(observation, serde_json::to_vec(&line)?);
        }
    }
    let call_audio: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM observations WHERE id = ANY($1) AND source_id = $2")
            .bind(&input_ids)
            .bind(SourceKind::CallAudio.as_str())
            .fetch_all(&mut *connection)
            .await?;
    for observation in input_ids {
        // A call audio line keeps its shape; the loop above decided its body.
        if !call_audio.contains(&observation) {
            erased_bodies
                .entry(observation)
                .or_insert_with(|| ERASED_BODY.to_vec());
        }
    }
    let mut erased_count = 0_u64;
    for (observation, raw) in &erased_bodies {
        erased_count += write_erased(connection, meeting, *observation, raw).await?;
    }
    let ids: Vec<Uuid> = erased_bodies.keys().copied().collect();
    sqlx::query("DELETE FROM search_documents WHERE observation_id = ANY($1)")
        .bind(&ids)
        .execute(&mut *connection)
        .await?;
    Ok(erased_count)
}

/// The line without its words and voice vectors. `None` for a line that holds no content.
/// The media lines are the media module's: their erase goes through its port.
pub(super) fn without_content(line: CallAudioLine) -> Option<CallAudioLine> {
    match line {
        CallAudioLine::TranscriptWindow {
            call_key,
            stem,
            window,
            window_started_at,
            provider,
            words,
        } => (!words.is_empty()).then(|| CallAudioLine::TranscriptWindow {
            call_key,
            stem,
            window,
            window_started_at,
            provider,
            words: Vec::new(),
        }),
        CallAudioLine::Diarization {
            call_key,
            at,
            turns,
            voices,
        } => (!voices.is_empty()).then(|| CallAudioLine::Diarization {
            call_key,
            at,
            turns,
            voices: Vec::new(),
        }),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => None,
    }
}

/// Replaces one observation's bytes, body and hash, once. Returns 1 when it wrote, 0 when the
/// line was already erased.
pub(super) async fn write_erased(
    connection: &mut PgConnection,
    meeting: MeetingId,
    observation: Uuid,
    raw: &[u8],
) -> Result<u64> {
    let recorded = sqlx::query(
        "INSERT INTO observation_erasures (observation_id, meeting_id) VALUES ($1, $2)
         ON CONFLICT (observation_id) DO NOTHING",
    )
    .bind(observation)
    .bind(meeting.as_uuid())
    .execute(&mut *connection)
    .await?;
    if recorded.rows_affected() == 0 {
        return Ok(0);
    }
    let body: serde_json::Value = serde_json::from_slice(raw)?;
    sqlx::query("UPDATE observations SET raw = $2, body = $3, content_sha256 = $4 WHERE id = $1")
        .bind(observation)
        .bind(raw)
        .bind(&body)
        .bind(Sha256::digest(raw).to_vec())
        .execute(&mut *connection)
        .await?;
    Ok(1)
}

/// Deletes the meeting's derived rows that hold content, and blanks its titles and job errors.
/// Derived data is rebuildable from observations, and these observations are now erased.
async fn erase_derived(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    for statement in [
        "DELETE FROM search_documents WHERE meeting_id = $1",
        "DELETE FROM meeting_transcripts WHERE meeting_id = $1",
        "DELETE FROM meeting_calendar_matches WHERE meeting_id = $1",
        "DELETE FROM extractions WHERE meeting_id = $1",
        "DELETE FROM note_correction_replays WHERE meeting_id = $1",
        "DELETE FROM note_corrections WHERE meeting_id = $1",
        "DELETE FROM note_revisions WHERE meeting_id = $1",
        "DELETE FROM projection_files WHERE meeting_id = $1",
        "DELETE FROM note_projections WHERE meeting_id = $1",
        // An mc-imported meeting's note records; the caller deleted the files.
        "DELETE FROM projection_sections
         WHERE projection_id IN (SELECT id FROM projections WHERE meeting_id = $1)",
        "DELETE FROM projections WHERE meeting_id = $1",
        // The call's speakers hold the names the owner and the name agent gave its voices.
        "DELETE FROM speaker_aliases
         WHERE call_id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
        "DELETE FROM speakers
         WHERE call_id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
        "UPDATE meetings SET title = NULL WHERE id = $1",
        // The call book keeps its own copy of the title; a captured meeting's key is its call.
        "UPDATE calls SET title = NULL
         WHERE id::text = (SELECT stream_key FROM meetings WHERE id = $1)",
        // An mc-imported meeting's frozen extraction and calendar match.
        "DELETE FROM legacy_extractions WHERE meeting_id = $1",
        "DELETE FROM calendar_matches WHERE meeting_id = $1",
        "UPDATE jobs SET last_error = NULL WHERE meeting_id = $1",
    ] {
        sqlx::query(statement)
            .bind(meeting.as_uuid())
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}
