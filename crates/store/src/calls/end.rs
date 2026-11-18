//! What a call's end starts: its meeting, the observation ids that revision reads, and the first
//! job. The meeting's stream key is the call id, so a rejoined call that ends again revises the
//! same meeting instead of adding one.

use lifefs_core::{ClosedSet, InputRevision, JobEvent, JobKind, MeetingId, PipelineVersion};
use sqlx::PgConnection;
use uuid::Uuid;

use super::row::CallRow;
use crate::jobs::row::{ErrorNote, apply};
use crate::jobs::select_jobs;
use crate::meetings::index_title;
use crate::{Result, clock};

pub(super) async fn queue_first_job(
    connection: &mut PgConnection,
    call: &CallRow,
    version: &PipelineVersion,
) -> Result<()> {
    let meeting = upsert_meeting(connection, call, version).await?;
    freeze_inputs(connection, call, &meeting).await?;
    if meeting.is_new {
        queue_transcribe(connection, &meeting).await
    } else {
        revise_jobs(connection, &meeting).await
    }
}

struct MeetingRevision {
    id: Uuid,
    input_revision: i64,
    is_new: bool,
}

async fn upsert_meeting(
    connection: &mut PgConnection,
    call: &CallRow,
    version: &PipelineVersion,
) -> Result<MeetingRevision> {
    let meeting = sqlx::query_as!(
        MeetingRevision,
        r#"INSERT INTO meetings (id, source_kind, source_id, stream_key, title, started_at,
                                 input_revision, pipeline_version)
           VALUES ($1, $2, $2, $3, $4, $5, 1, $6)
           ON CONFLICT (source_id, stream_key)
             DO UPDATE SET input_revision = meetings.input_revision + 1
           RETURNING id, input_revision, (xmax = 0) AS "is_new!""#,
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
    Ok(meeting)
}

/// One statement for the whole set: the observations of every session linked to the call.
async fn freeze_inputs(
    connection: &mut PgConnection,
    call: &CallRow,
    meeting: &MeetingRevision,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO meeting_inputs (meeting_id, input_revision, observation_id)
         SELECT $1, $2, o.id
         FROM call_sessions s
         JOIN observations o ON o.source_id = s.source_kind AND o.stream_key = s.stream_key
         WHERE s.call_id = $3",
        meeting.id,
        meeting.input_revision,
        call.id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

async fn queue_transcribe(connection: &mut PgConnection, meeting: &MeetingRevision) -> Result<()> {
    sqlx::query!(
        "INSERT INTO jobs (meeting_id, kind, state, input_revision)
         VALUES ($1, $2, 'queued', $3) ON CONFLICT (meeting_id, kind) DO NOTHING",
        meeting.id,
        JobKind::Transcribe.as_str(),
        meeting.input_revision,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The call ended again after a rejoin: every step starts over on the new revision.
async fn revise_jobs(connection: &mut PgConnection, meeting: &MeetingRevision) -> Result<()> {
    let now = clock::now(&mut *connection).await?;
    let event = JobEvent::InputRevised {
        revision: InputRevision::from_i64(meeting.input_revision),
    };
    let rows = select_jobs!(
        "WHERE meeting_id = $1 AND state <> 'cancelled' ORDER BY id FOR UPDATE",
        meeting.id
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in &rows {
        apply(&mut *connection, row, &event, now, ErrorNote::Clear).await?;
    }
    Ok(())
}
