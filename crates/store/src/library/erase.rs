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

use lifefs_core::{CallAudioLine, ClosedSet as _, MeetingId, SourceKind};
use sha2::{Digest as _, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use super::delete::{locked_erasure, owned_call_audio, record_transition, refused};
use super::erase_derived::erase_derived;
use super::erasure::{self, ErasureRefusal, MeetingErasureEvent};
use super::late::drop_search_rows;
use super::stray_stems::{StrayWindow, record_stray_stems};
use crate::call_audio::read_body;
use crate::{Result, Store, calls, clock};

/// The body an erased Meet or huddle line keeps.
pub(super) const ERASED_BODY: &[u8] = br#"{"erased":true}"#;

/// Why the media of a purged meeting is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaGone {
    /// The media module erased every copy.
    Erased,
    /// The meeting came from no call, or its call has no media record.
    NoMedia,
}

/// What [`Store::mark_meeting_purged`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingPurge {
    Purged,
    /// Purged, and the call's capture window lies inside its neighbouring calls' captures, so
    /// no call folder is listed for the desktop and any stray stems stay (decision 97).
    PurgedFoldersKept,
}

/// What [`Store::erase_meeting_content`] erased. Counts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentErasure {
    pub erased_observations: u64,
}

impl Store {
    /// Erases the content of a deleted meeting whose undo window is over, in one transaction:
    /// its transcripts with their echo judgements and merged audio lists, extractions, calendar
    /// match, note revisions and corrections, note and export records, the owner's own notes,
    /// search entries, titles, the call's speakers and voices, job error texts, the chat steps
    /// that cite it and the content of its observations. The files on disk are the caller's to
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
        erase_owner_notes(&mut transaction, meeting).await?;
        sqlx::query!(
            "UPDATE meeting_deletions SET state = $2, content_erased_at = now()
             WHERE meeting_id = $1",
            meeting.as_uuid(),
            erased.as_str(),
        )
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
    pub async fn mark_meeting_purged(
        &self,
        meeting: MeetingId,
        gone: MediaGone,
    ) -> Result<MeetingPurge> {
        let mut transaction = self.pool.begin().await?;
        // The stray stems window reads the call book, so its lock comes first, as in the
        // content erase.
        calls::lock(&mut transaction).await?;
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
            return Ok(MeetingPurge::Purged);
        }
        sqlx::query!(
            "UPDATE meeting_deletions SET state = $2, purged_at = now() WHERE meeting_id = $1",
            meeting.as_uuid(),
            purged.as_str(),
        )
        .execute(&mut *transaction)
        .await?;
        record_transition(&mut transaction, meeting, (current, purged), event).await?;
        // A call that never finalized has no record, and a second capture of a call is in no
        // record, so their folders are erased by the call's capture window (decision 97).
        let window = record_stray_stems(&mut transaction, meeting).await?;
        transaction.commit().await?;
        Ok(match window {
            StrayWindow::Recorded | StrayWindow::NoCapture => MeetingPurge::Purged,
            StrayWindow::Empty => MeetingPurge::PurgedFoldersKept,
        })
    }
}

/// Deletes the owner's own notes on the meeting. No observation rebuilds them, but they are the
/// owner's text about the call, so they go with its content.
async fn erase_owner_notes(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    sqlx::query!(
        "DELETE FROM owner_notes WHERE meeting_id = $1",
        meeting.as_uuid()
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Rewrites every observation of the meeting that still holds content, and drops their search
/// entries. Returns how many it rewrote.
async fn erase_observations(connection: &mut PgConnection, meeting: MeetingId) -> Result<u64> {
    let stream_key = sqlx::query_scalar!(
        "SELECT stream_key FROM meetings WHERE id = $1",
        meeting.as_uuid(),
    )
    .fetch_one(&mut *connection)
    .await?;
    let mut erased_bodies: BTreeMap<Uuid, Vec<u8>> = BTreeMap::new();
    let input_ids = input_and_hidden_ids(connection, meeting).await?;
    for (observation, raw) in owned_call_audio(connection, &stream_key).await? {
        if let Some(line) = without_content(read_body(&raw)?) {
            erased_bodies.insert(observation, serde_json::to_vec(&line)?);
        }
    }
    let call_audio = sqlx::query_scalar!(
        "SELECT id FROM observations WHERE id = ANY($1) AND source_id = $2",
        &input_ids,
        SourceKind::CallAudio.as_str(),
    )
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
    drop_search_rows(connection, &ids).await?;
    Ok(erased_count)
}

/// Every observation of any input revision of the meeting, and every one its delete hid.
async fn input_and_hidden_ids(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar!(
        r#"SELECT DISTINCT input.id AS "id!" FROM meeting_inputs
         CROSS JOIN LATERAL unnest(meeting_inputs.observation_ids) AS input (id)
         WHERE meeting_inputs.meeting_id = $1
         UNION SELECT observation_id FROM meeting_deletion_observations WHERE meeting_id = $1"#,
        meeting.as_uuid(),
    )
    .fetch_all(connection)
    .await?)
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
            audio,
            heard_as,
        } => (!words.is_empty()).then(|| CallAudioLine::TranscriptWindow {
            call_key,
            stem,
            window,
            window_started_at,
            provider,
            words: Vec::new(),
            // Lengths and speech times hold no words.
            audio,
            heard_as,
        }),
        CallAudioLine::Diarization {
            call_key,
            stem,
            at,
            turns,
            voices,
        } => (!voices.is_empty()).then(|| CallAudioLine::Diarization {
            call_key,
            stem,
            at,
            turns,
            voices: Vec::new(),
        }),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => None,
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
    let recorded = sqlx::query!(
        "INSERT INTO observation_erasures (observation_id, meeting_id) VALUES ($1, $2)
         ON CONFLICT (observation_id) DO NOTHING",
        observation,
        meeting.as_uuid(),
    )
    .execute(&mut *connection)
    .await?;
    if recorded.rows_affected() == 0 {
        return Ok(0);
    }
    let body: serde_json::Value = serde_json::from_slice(raw)?;
    sqlx::query!(
        "UPDATE observations SET raw = $2, body = $3, content_sha256 = $4 WHERE id = $1",
        observation,
        raw,
        &body,
        Sha256::digest(raw).to_vec(),
    )
    .execute(&mut *connection)
    .await?;
    Ok(1)
}
