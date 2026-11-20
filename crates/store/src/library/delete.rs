//! A meeting's delete and its undo (decision 65). The delete hides the meeting, stops its jobs
//! and records which observations it hides; the undo shows it again until the purge is due.
//! Every state change goes through [`erasure::step`].

use lifefs_core::{CallId, ClosedSet as _, MeetingId, SourceKind};
use sqlx::{PgConnection, Row as _};
use time::OffsetDateTime;
use uuid::Uuid;

use super::erasure::{self, ErasureRefusal, MeetingErasure, MeetingErasureEvent};
use crate::call_audio::{key_book, read_body, said_at};
use crate::meeting_pipeline::cancel_active_jobs;
use crate::{Error, Result, Store, calls, clock};

/// What a delete request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingDeletion {
    /// Hidden now. The purge erases the content 30 days later unless the delete is undone.
    Deleted,
    /// The call behind the meeting has not ended. Nothing changed.
    RefusedLive,
}

/// What an undo request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingRestoreOutcome {
    /// The library shows the meeting again. Jobs the delete stopped stay cancelled until a
    /// person retries one, as after any cancel (decision 53).
    Restored,
    /// The purge has erased the content, or is erasing it. Nothing changed.
    Erased,
}

impl Store {
    /// Hides the meeting, stops its queued, leased and waiting jobs, and records the
    /// observations search must leave out. `None` when the meeting is unknown or already
    /// deleted.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored call audio line that does not read,
    /// [`crate::Error::Database`].
    pub async fn delete_meeting(&self, meeting: MeetingId) -> Result<Option<MeetingDeletion>> {
        let id = meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        // The call book lock keeps the ownership rule's answer fixed while the hidden lines
        // are listed; the row lock makes two deletes of one meeting run one after the other.
        calls::lock(&mut transaction).await?;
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
        let now = clock::now(&mut transaction).await?;
        let hidden = erasure::step(
            MeetingErasure::Shown,
            MeetingErasureEvent::Deleted { at: now },
            now,
        )
        .map_err(refused)?;
        let MeetingErasure::Hidden { purge_after } = hidden else {
            return Err(refused(ErasureRefusal::AlreadyDeleted));
        };
        insert_deletion(&mut transaction, meeting, now, (purge_after, hidden)).await?;
        let deleted = MeetingErasureEvent::Deleted { at: now };
        record_transition(
            &mut transaction,
            meeting,
            (MeetingErasure::Shown, hidden),
            deleted,
        )
        .await?;
        cancel_active_jobs(&mut transaction, meeting).await?;
        let observations = meeting_observations(&mut transaction, meeting, &stream_key).await?;
        sqlx::query(
            "INSERT INTO meeting_deletion_observations (meeting_id, observation_id)
             SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(&observations)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Some(MeetingDeletion::Deleted))
    }

    /// Undoes a delete whose purge has not started. `None` when the meeting is unknown or not
    /// deleted.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored state outside the lifecycle,
    /// [`crate::Error::Database`].
    pub async fn restore_meeting(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingRestoreOutcome>> {
        let mut transaction = self.pool.begin().await?;
        let Some(current) = locked_erasure(&mut transaction, meeting).await? else {
            return Ok(None);
        };
        let now = clock::now(&mut transaction).await?;
        let shown = match erasure::step(current, MeetingErasureEvent::Restored, now) {
            Ok(shown) => shown,
            Err(ErasureRefusal::UndoWindowOver) => return Ok(Some(MeetingRestoreOutcome::Erased)),
            Err(
                refusal @ (ErasureRefusal::AlreadyDeleted
                | ErasureRefusal::NotDeleted
                | ErasureRefusal::PurgeNotDue
                | ErasureRefusal::ContentNotErased),
            ) => return Err(refused(refusal)),
        };
        // The hidden-observation rows go with the row, by the foreign key's cascade.
        sqlx::query("DELETE FROM meeting_deletions WHERE meeting_id = $1")
            .bind(meeting.as_uuid())
            .execute(&mut *transaction)
            .await?;
        let restored = MeetingErasureEvent::Restored;
        record_transition(&mut transaction, meeting, (current, shown), restored).await?;
        transaction.commit().await?;
        Ok(Some(MeetingRestoreOutcome::Restored))
    }
}

/// The delete's row: hidden from `deleted_at` until `purge_after`.
async fn insert_deletion(
    connection: &mut PgConnection,
    meeting: MeetingId,
    deleted_at: jiff::Timestamp,
    (purge_after, hidden): (jiff::Timestamp, MeetingErasure),
) -> Result<()> {
    sqlx::query(
        "INSERT INTO meeting_deletions (meeting_id, deleted_at, purge_after, state)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(meeting.as_uuid())
    .bind(clock::to_db(deleted_at, "deleted_at")?)
    .bind(clock::to_db(purge_after, "purge_after")?)
    .bind(hidden.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

/// The meeting's delete state, with its row locked. `None` when it is not deleted.
pub(super) async fn locked_erasure(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Option<MeetingErasure>> {
    let Some(row) = sqlx::query(
        "SELECT state, purge_after FROM meeting_deletions WHERE meeting_id = $1 FOR UPDATE",
    )
    .bind(meeting.as_uuid())
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };
    let state: String = row.try_get("state")?;
    let purge_after: OffsetDateTime = row.try_get("purge_after")?;
    MeetingErasure::from_row(&state, clock::from_db(purge_after, "purge_after")?).map(Some)
}

/// Appends one accepted step, `(from, to)`, and the event that caused it to the meeting's
/// erasure history.
pub(super) async fn record_transition(
    connection: &mut PgConnection,
    meeting: MeetingId,
    (from, to): (MeetingErasure, MeetingErasure),
    event: MeetingErasureEvent,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO meeting_erasure_transitions (meeting_id, from_state, to_state, event)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(meeting.as_uuid())
    .bind(from.as_str())
    .bind(to.as_str())
    .bind(event.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) const fn refused(refusal: ErasureRefusal) -> Error {
    Error::Invalid {
        field: "meeting_erasure",
        reason: match refusal {
            ErasureRefusal::AlreadyDeleted => "the meeting is already deleted",
            ErasureRefusal::NotDeleted => "the meeting is not deleted",
            ErasureRefusal::UndoWindowOver => "the meeting's content is erased",
            ErasureRefusal::PurgeNotDue => "the purge is not due",
            ErasureRefusal::ContentNotErased => "the content is not erased",
        },
    }
}

/// Every observation of the meeting: each id of every input revision, and each call audio line
/// the ownership rule gives the meeting's call. Call audio lines are not in the input, and one
/// Meet code names every call of a recurring meeting, so the rule picks this call's lines.
async fn meeting_observations(
    connection: &mut PgConnection,
    meeting: MeetingId,
    stream_key: &str,
) -> Result<Vec<Uuid>> {
    let mut observations: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT input.id FROM meeting_inputs
         CROSS JOIN LATERAL unnest(meeting_inputs.observation_ids) AS input (id)
         WHERE meeting_inputs.meeting_id = $1",
    )
    .bind(meeting.as_uuid())
    .fetch_all(&mut *connection)
    .await?;
    for (observation, _raw) in owned_call_audio(connection, stream_key).await? {
        observations.push(observation);
    }
    observations.sort_unstable();
    observations.dedup();
    Ok(observations)
}

/// The call audio lines the meeting's call owns, with their stored bytes. Empty for a meeting
/// that came from no call.
pub(super) async fn owned_call_audio(
    connection: &mut PgConnection,
    stream_key: &str,
) -> Result<Vec<(Uuid, Vec<u8>)>> {
    let Some(row) = sqlx::query("SELECT id, meeting_key FROM calls WHERE id::text = $1")
        .bind(stream_key)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(Vec::new());
    };
    let call = CallId::from_uuid(row.try_get("id")?);
    let key: String = row.try_get("meeting_key")?;
    let book = key_book(connection, &key).await?;
    let stored_lines = sqlx::query(
        "SELECT id, raw FROM observations WHERE source_id = $1 AND stream_key = $2
         ORDER BY id FOR UPDATE",
    )
    .bind(SourceKind::CallAudio.as_str())
    .bind(&key)
    .fetch_all(&mut *connection)
    .await?;
    let mut owned = Vec::new();
    for stored_line in stored_lines {
        let raw: Vec<u8> = stored_line.try_get("raw")?;
        if book.owning_call(said_at(&read_body(&raw)?)) == Some(call) {
            owned.push((stored_line.try_get("id")?, raw));
        }
    }
    Ok(owned)
}
