//! What a call's end starts: its meeting and the meeting's input, the observation ids of every
//! line of the call. The meeting's stream key is the call id, so a rejoined call that
//! ends again submits a new input to the same meeting instead of adding one.

use lifefs_core::{CallId, MeetingId, PipelineVersion};
use sqlx::PgConnection;
use uuid::Uuid;

use super::row::CallRow;
use crate::Result;
use crate::meeting_pipeline::{Resubmit, submit_input_in};
use crate::meetings::index_title;

/// Submits the call's lines as its meeting's input, in the caller's transaction. The first end
/// queues `transcribe`; a later end, or a late line said before the end, opens the next revision
/// when the set changed.
pub(super) async fn queue_first_job(
    connection: &mut PgConnection,
    call: &CallRow,
    version: &PipelineVersion,
) -> Result<()> {
    let meeting = upsert_meeting(connection, call, version).await?;
    // One statement for the whole set.
    let observations = sqlx::query_scalar!(
        "SELECT observation_id FROM call_lines WHERE call_id = $1 AND is_input",
        call.id,
    )
    .fetch_all(&mut *connection)
    .await?;
    submit_input_in(connection, meeting, observations, Resubmit::WhenChanged).await?;
    Ok(())
}

struct MeetingRow {
    id: Uuid,
    title: Option<String>,
}

/// The call's meeting, made on its first end with the call's title. A later end gives the
/// call's title only to a meeting with none, so a generated title stands, and a purged
/// meeting stays untitled: the purge blanks the call's title too. `index_title` skips a deleted
/// meeting. The revision is the input's business, so a later end leaves it as it is.
async fn upsert_meeting(
    connection: &mut PgConnection,
    call: &CallRow,
    version: &PipelineVersion,
) -> Result<MeetingId> {
    let meeting = sqlx::query_as!(
        MeetingRow,
        r#"INSERT INTO meetings (id, source_kind, source_id, stream_key, title, started_at,
                                 input_revision, pipeline_version)
           VALUES ($1, $2, $2, $3, (SELECT title FROM calls WHERE id = $6), $4, 1, $5)
           ON CONFLICT (source_id, stream_key) DO UPDATE
             SET title = coalesce(meetings.title, EXCLUDED.title)
           RETURNING id, title"#,
        MeetingId::mint().as_uuid(),
        call.source_kind,
        call.id.to_string(),
        call.started_at,
        version.as_str(),
        call.id,
    )
    .fetch_one(&mut *connection)
    .await?;
    if let Some(title) = &meeting.title {
        index_title(connection, meeting.id, title).await?;
    }
    Ok(MeetingId::from_uuid(meeting.id))
}

/// Names a call that has no title, and its meeting when that has none, from an old build's
/// `titled` line. A call or meeting with a title keeps it, and a hidden call, or the call of a
/// deleted meeting, stays untitled: the purge blanked its title on purpose.
pub(super) async fn title_untitled(
    connection: &mut PgConnection,
    call: CallId,
    title: &str,
) -> Result<()> {
    sqlx::query!(
        "UPDATE calls SET title = $2
         WHERE id = $1 AND title IS NULL
           AND NOT EXISTS (SELECT 1 FROM hidden_calls WHERE call_id = $1)
           AND NOT EXISTS (
             SELECT 1 FROM meetings m JOIN meeting_deletions d ON d.meeting_id = m.id
             WHERE m.source_id = calls.source_kind AND m.stream_key = calls.id::text)",
        call.as_uuid(),
        title,
    )
    .execute(&mut *connection)
    .await?;
    let meeting = sqlx::query_scalar!(
        "UPDATE meetings m SET title = $2
         FROM calls c
         WHERE c.id = $1 AND m.source_id = c.source_kind AND m.stream_key = c.id::text
           AND m.title IS NULL
           AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
         RETURNING m.id",
        call.as_uuid(),
        title,
    )
    .fetch_optional(&mut *connection)
    .await?;
    if let Some(meeting) = meeting {
        index_title(connection, meeting, title).await?;
    }
    Ok(())
}
