//! Lines that reach a deleted meeting after its delete. A late Meet or huddle line comes in
//! through a new input revision; a late call audio line comes from the desktop with no input.
//! While the meeting is hidden, each joins the hidden set that search leaves out. Once the
//! content is erased, each is erased on arrival, so the purge's promise holds for lines that
//! come later.

use lifefs_core::{CallId, ClosedSet as _, MeetingId, SourceKind};
use sqlx::PgConnection;
use uuid::Uuid;

use super::delete::{locked_erasure, owned_call_audio};
use super::erase::{ERASED_BODY, without_content, write_erased};
use super::erasure::MeetingErasure;
use crate::call_audio::read_body;
use crate::{Result, Store, calls};

impl Store {
    /// Hides or erases the call audio lines received since the last check, for at most `limit`
    /// deleted meetings whose call's key has such lines. Returns how many meetings it checked.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored line that does not read,
    /// [`crate::Error::Database`].
    pub async fn cover_late_call_audio(&self, limit: u32) -> Result<u64> {
        // Joins a call to its meeting by the key `calls::read::meeting_of` states.
        let meetings = sqlx::query_scalar!(
            "SELECT d.meeting_id FROM meeting_deletions d
             JOIN meetings m ON m.id = d.meeting_id
             JOIN calls c ON c.id::text = m.stream_key
             WHERE EXISTS (
               SELECT 1 FROM observations o
               WHERE o.source_id = $2 AND o.stream_key = c.meeting_key
                 AND o.received_at > coalesce(d.late_lines_checked_at, '-infinity'))
             ORDER BY d.meeting_id
             LIMIT $1",
            i64::from(limit),
            SourceKind::CallAudio.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        for meeting in &meetings {
            let mut transaction = self.pool.begin().await?;
            // The call book lock keeps the ownership answer and the newest line fixed.
            calls::lock(&mut transaction).await?;
            cover_call_audio(&mut transaction, MeetingId::from_uuid(*meeting)).await?;
            transaction.commit().await?;
        }
        Ok(u64::try_from(meetings.len()).unwrap_or(u64::MAX))
    }
}

/// Covers the call audio of `call` when its meeting is deleted, in the caller's transaction
/// under the call book lock. A call book write or a capture edge moved stored lines into the
/// call, and their received time is older than the last check, so the late sweep would miss
/// them.
///
/// # Errors
/// As [`Store::cover_late_call_audio`].
pub(crate) async fn cover_moved_call_audio(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<()> {
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    let meeting = sqlx::query_scalar!(
        "SELECT d.meeting_id FROM meeting_deletions d
         JOIN meetings m ON m.id = d.meeting_id
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE c.id = $1",
        call.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    match meeting {
        Some(meeting) => cover_call_audio(connection, MeetingId::from_uuid(meeting)).await,
        None => Ok(()),
    }
}

async fn cover_call_audio(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    let Some(state) = locked_erasure(connection, meeting).await? else {
        return Ok(());
    };
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    let row = sqlx::query!(
        r#"SELECT m.stream_key, (SELECT max(o.received_at) FROM observations o
                                WHERE o.source_id = $2 AND o.stream_key = c.meeting_key)
                               AS "newest_received_at?"
         FROM meetings m JOIN calls c ON c.id::text = m.stream_key WHERE m.id = $1"#,
        meeting.as_uuid(),
        SourceKind::CallAudio.as_str(),
    )
    .fetch_one(&mut *connection)
    .await?;
    let newest_received_at = row.newest_received_at;
    let owned = owned_call_audio(connection, &row.stream_key).await?;
    match state {
        MeetingErasure::Hidden { .. } => {
            let ids: Vec<Uuid> = owned.iter().map(|(id, _raw)| *id).collect();
            hide(connection, meeting, &ids).await?;
        }
        MeetingErasure::ContentErased | MeetingErasure::Purged => {
            let mut erased = Vec::new();
            for (observation, raw) in owned {
                if let Some(line) = without_content(read_body(&raw)?) {
                    write_erased(
                        connection,
                        meeting,
                        observation,
                        &serde_json::to_vec(&line)?,
                    )
                    .await?;
                    erased.push(observation);
                }
            }
            drop_search_rows(connection, &erased).await?;
        }
        // A row in `meeting_deletions` is never shown.
        MeetingErasure::Shown => {}
    }
    sqlx::query!(
        "UPDATE meeting_deletions SET late_lines_checked_at = $2 WHERE meeting_id = $1",
        meeting.as_uuid(),
        newest_received_at,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Covers a new input revision of a meeting, inside the transaction that records it: hides its
/// observations while the meeting is hidden, and erases them once the content is erased. A
/// meeting that is not deleted is left alone. No title needs erasing here: the purge blanked the
/// meeting's and the call's titles, and a later call end copies only the call's blank title.
pub(crate) async fn cover_new_input(
    connection: &mut PgConnection,
    meeting: MeetingId,
    ids: &[Uuid],
) -> Result<()> {
    let Some(state) = locked_erasure(connection, meeting).await? else {
        return Ok(());
    };
    match state {
        MeetingErasure::Hidden { .. } => hide(connection, meeting, ids).await,
        MeetingErasure::ContentErased | MeetingErasure::Purged => {
            // A call audio line keeps its shape; `cover_late_call_audio` erases it.
            let caption_ids = sqlx::query_scalar!(
                "SELECT id FROM observations WHERE id = ANY($1) AND source_id <> $2",
                ids,
                SourceKind::CallAudio.as_str(),
            )
            .fetch_all(&mut *connection)
            .await?;
            for observation in &caption_ids {
                write_erased(connection, meeting, *observation, ERASED_BODY).await?;
            }
            drop_search_rows(connection, &caption_ids).await?;
            sqlx::query!(
                "DELETE FROM search_documents WHERE meeting_id = $1",
                meeting.as_uuid(),
            )
            .execute(&mut *connection)
            .await?;
            Ok(())
        }
        MeetingErasure::Shown => Ok(()),
    }
}

async fn hide(connection: &mut PgConnection, meeting: MeetingId, ids: &[Uuid]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO meeting_deletion_observations (meeting_id, observation_id)
         SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
        meeting.as_uuid(),
        ids,
    )
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) async fn drop_search_rows(connection: &mut PgConnection, ids: &[Uuid]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM search_documents WHERE observation_id = ANY($1)",
        ids,
    )
    .execute(connection)
    .await?;
    Ok(())
}
