//! What a call's end starts: its meeting and the meeting's input, the observation ids of every
//! line of the call. The meeting's stream key is the call id, so a rejoined call that
//! ends again submits a new input to the same meeting instead of adding one.

use lifefs_core::{MeetingId, PipelineVersion};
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
    is_new: bool,
}

/// The call's meeting, made on its first end. The revision is the input's business, so a
/// later end leaves the row as it is.
async fn upsert_meeting(
    connection: &mut PgConnection,
    call: &CallRow,
    version: &PipelineVersion,
) -> Result<MeetingId> {
    let meeting = sqlx::query_as!(
        MeetingRow,
        r#"INSERT INTO meetings (id, source_kind, source_id, stream_key, title, started_at,
                                 input_revision, pipeline_version)
           VALUES ($1, $2, $2, $3, $4, $5, 1, $6)
           ON CONFLICT (source_id, stream_key) DO UPDATE SET id = meetings.id
           RETURNING id, (xmax = 0) AS "is_new!""#,
        MeetingId::mint().as_uuid(),
        call.source_kind,
        call.id.to_string(),
        call.title.as_deref(),
        call.started_at,
        version.as_str(),
    )
    .fetch_one(&mut *connection)
    .await?;
    if meeting.is_new
        && let Some(title) = &call.title
    {
        index_title(connection, meeting.id, title).await?;
    }
    Ok(MeetingId::from_uuid(meeting.id))
}
