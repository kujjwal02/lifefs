//! Read side of the call book, for the tray, the inspector and the CLI.

use lifefs_core::{Call, CallId, MeetingId, ObservationId, SourceKind};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{CallRecord, CallTransitionRecord};
use crate::meeting_pipeline::NoteState;
use crate::{Error, Result, clock};

const MAX_RECENT_CALLS: u32 = 100;

/// How far a call's note got: open, or the note state of its meeting's current revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteProgress {
    /// The call has not ended, or ended without a meeting input yet.
    CallOpen,
    Note(NoteState),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentCall {
    pub record: CallRecord,
    /// `None` until the call first ends.
    pub meeting: Option<MeetingId>,
    pub note: NoteProgress,
    /// The note file, once one was written.
    pub note_path: Option<String>,
    /// The newest failed job of the meeting, for a failed note state.
    pub failed_job_id: Option<i64>,
}

struct RecordRow {
    id: Uuid,
    source_kind: String,
    title: Option<String>,
    call: serde_json::Value,
    started_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    session_id: String,
    session_ids: Vec<String>,
    observation_count: i64,
}

impl RecordRow {
    fn record(self) -> Result<CallRecord> {
        Ok(CallRecord {
            id: CallId::from_uuid(self.id),
            source_kind: self.source_kind.parse::<SourceKind>()?,
            title: self.title,
            call: serde_json::from_value::<Call>(self.call)?,
            started_at: clock::from_db(self.started_at, "started_at")?,
            updated_at: clock::from_db(self.updated_at, "updated_at")?,
            session_id: self.session_id,
            session_ids: self.session_ids,
            observation_count: u64::try_from(self.observation_count).map_err(|_| {
                Error::Corrupt {
                    field: "observation_count",
                }
            })?,
        })
    }
}

/// Selects every [`RecordRow`] column of `calls c`, then `$tail` with its arguments.
macro_rules! select_records {
    ($tail:literal $(, $argument:expr)* $(,)?) => {
        sqlx::query_as!(
            RecordRow,
            r#"SELECT c.id, c.source_kind, c.title, c.call, c.started_at, c.updated_at,
                      (SELECT o.stream_key FROM call_lines l
                       JOIN observations o ON o.id = l.observation_id
                       WHERE l.call_id = c.id ORDER BY l.id DESC LIMIT 1) AS "session_id!",
                      ARRAY(SELECT s.stream_key FROM call_sessions s
                            WHERE s.call_id = c.id AND s.state = 'attached'
                            ORDER BY s.linked_at, s.stream_key) AS "session_ids!",
                      (SELECT count(*) FROM call_lines l WHERE l.call_id = c.id)
                        AS "observation_count!"
               FROM calls c "# + $tail
            $(, $argument)*
        )
    };
}

pub(super) async fn record(connection: &mut PgConnection, id: CallId) -> Result<CallRecord> {
    select_records!("WHERE c.id = $1", id.as_uuid())
        .fetch_optional(connection)
        .await?
        .ok_or(Error::CallNotFound(id))?
        .record()
}

pub(super) async fn live(connection: &mut PgConnection) -> Result<Vec<CallRecord>> {
    select_records!("WHERE c.state <> 'ended' ORDER BY c.started_at DESC, c.id DESC")
        .fetch_all(connection)
        .await?
        .into_iter()
        .map(RecordRow::record)
        .collect()
}

/// One row of [`recent`]: a call with the meeting its end made and that meeting's note.
struct RecentRow {
    id: Uuid,
    source_kind: String,
    title: Option<String>,
    call: serde_json::Value,
    started_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    session_id: String,
    session_ids: Vec<String>,
    observation_count: i64,
    meeting_id: Option<Uuid>,
    note_state: Option<String>,
    note_path: Option<String>,
    stopped_job_id: Option<i64>,
}

/// Selects every [`RecentRow`] column of `calls c` with its meeting, note state, note file and
/// newest stopped job, then `$tail` with its arguments. The `hidden_calls` view leaves out an
/// ended call whose meeting the user deleted.
macro_rules! select_recent {
    ($tail:literal $(, $argument:expr)* $(,)?) => {
        // Joins a call to its meeting by the key `calls::read::meeting_of` states.
        sqlx::query_as!(
            RecentRow,
            r#"SELECT c.id, c.source_kind, c.title, c.call, c.started_at, c.updated_at,
                      (SELECT o.stream_key FROM call_lines l
                       JOIN observations o ON o.id = l.observation_id
                       WHERE l.call_id = c.id ORDER BY l.id DESC LIMIT 1) AS "session_id!",
                      ARRAY(SELECT s.stream_key FROM call_sessions s
                            WHERE s.call_id = c.id AND s.state = 'attached'
                            ORDER BY s.linked_at, s.stream_key) AS "session_ids!",
                      (SELECT count(*) FROM call_lines l WHERE l.call_id = c.id)
                        AS "observation_count!",
                      m.id AS "meeting_id?", notes.note_state AS "note_state?",
                      projection.note_path AS "note_path?", stopped.id AS "stopped_job_id?"
               FROM calls c
               LEFT JOIN meetings m
                 ON m.source_id IN ('meet', 'slack-huddle') AND m.stream_key = c.id::text
               LEFT JOIN meeting_note_states notes ON notes.meeting_id = m.id
               LEFT JOIN note_projections projection ON projection.meeting_id = m.id
               LEFT JOIN LATERAL (
                 SELECT j.id FROM jobs j
                 WHERE j.meeting_id = m.id AND j.state IN ('failed', 'cancelled')
                 ORDER BY j.input_revision DESC, j.updated_at DESC, j.id DESC LIMIT 1
               ) AS stopped ON true
               WHERE c.id NOT IN (SELECT call_id FROM hidden_calls) "# + $tail
            $(, $argument)*
        )
    };
}

/// Every open call and the `limit` newest calls, newest first, for the debug bundle.
pub(crate) async fn open_and_recent(
    connection: &mut PgConnection,
    limit: u32,
) -> Result<Vec<RecentCall>> {
    if limit == 0 || limit > MAX_RECENT_CALLS {
        return Err(Error::Invalid {
            field: "limit",
            reason: "outside 1 to 100",
        });
    }
    let rows = select_recent!(
        "AND (c.state <> 'ended'
              OR c.id IN (SELECT shown.id FROM calls shown
                          WHERE shown.id NOT IN (SELECT call_id FROM hidden_calls)
                          ORDER BY shown.started_at DESC, shown.id DESC LIMIT $1))
         ORDER BY c.started_at DESC, c.id DESC",
        i64::from(limit)
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter().map(recent_call).collect()
}

/// The `limit` newest calls, each with the meeting its end made and how far its note got. One
/// statement, so the note state and the stopped job come from one snapshot.
pub(super) async fn recent(connection: &mut PgConnection, limit: u32) -> Result<Vec<RecentCall>> {
    if limit == 0 || limit > MAX_RECENT_CALLS {
        return Err(Error::Invalid {
            field: "limit",
            reason: "outside 1 to 100",
        });
    }
    let rows = select_recent!(
        "ORDER BY c.started_at DESC, c.id DESC LIMIT $1",
        i64::from(limit)
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter().map(recent_call).collect()
}

/// An open call shows as open even when an earlier end already made a note: a rejoin will
/// revise it.
fn recent_call(row: RecentRow) -> Result<RecentCall> {
    let meeting = row.meeting_id.map(MeetingId::from_uuid);
    let note_state = row
        .note_state
        .as_deref()
        .map(NoteState::parse)
        .transpose()?;
    let record = RecordRow {
        id: row.id,
        source_kind: row.source_kind,
        title: row.title,
        call: row.call,
        started_at: row.started_at,
        updated_at: row.updated_at,
        session_id: row.session_id,
        session_ids: row.session_ids,
        observation_count: row.observation_count,
    }
    .record()?;
    let is_open = !matches!(record.call, Call::Ended { .. });
    let note = match note_state {
        Some(state) if !is_open => NoteProgress::Note(state),
        Some(_) | None => NoteProgress::CallOpen,
    };
    let note_path = row.note_path.filter(|_| !is_open);
    let failed_job_id = match note {
        NoteProgress::Note(
            NoteState::SummaryFailed
            | NoteState::NoteFailed
            | NoteState::Cancelled
            | NoteState::EditsBlockNote,
        ) => row.stopped_job_id,
        NoteProgress::CallOpen
        | NoteProgress::Note(NoteState::NoteReady | NoteState::WritingNote | NoteState::TooShort) => {
            None
        }
    };
    Ok(RecentCall {
        record,
        meeting,
        note,
        note_path,
        failed_job_id,
    })
}

pub(super) async fn transitions(
    connection: &mut PgConnection,
    id: CallId,
) -> Result<Vec<CallTransitionRecord>> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM calls WHERE id = $1) AS "exists!""#,
        id.as_uuid()
    )
    .fetch_one(&mut *connection)
    .await?;
    if !exists {
        return Err(Error::CallNotFound(id));
    }
    Ok(transitions_of(connection, &[id])
        .await?
        .into_iter()
        .map(|(_, transition)| transition)
        .collect())
}

/// Every transition of `calls`, by call and oldest first, in one statement.
pub(crate) async fn transitions_of(
    connection: &mut PgConnection,
    calls: &[CallId],
) -> Result<Vec<(CallId, CallTransitionRecord)>> {
    let ids: Vec<Uuid> = calls.iter().map(|call| call.as_uuid()).collect();
    let rows = sqlx::query!(
        "SELECT call_id, at, from_state, to_state, cause, event, observation_id
         FROM call_transitions WHERE call_id = ANY($1) ORDER BY call_id, id",
        &ids,
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok((
                CallId::from_uuid(row.call_id),
                CallTransitionRecord {
                    at: clock::from_db(row.at, "at")?,
                    from: row.from_state.parse()?,
                    to: row.to_state.parse()?,
                    cause: row.cause.parse()?,
                    event: serde_json::from_value(row.event)?,
                    observation: row.observation_id.map(ObservationId::from_uuid),
                },
            ))
        })
        .collect()
}

/// The meeting made from `call`: a call's meeting is keyed by its source and the call id as the
/// stream key. `None` before the intake made one. This and [`call_of`] state the call-to-meeting
/// key; a query that joins the two inside a larger one names it here in a comment.
pub(crate) async fn meeting_of(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Option<MeetingId>> {
    let meeting = sqlx::query_scalar!(
        "SELECT m.id FROM meetings m
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE c.id = $1",
        call.as_uuid(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(meeting.map(MeetingId::from_uuid))
}

/// The call `meeting` was made from, by the key [`meeting_of`] reads. `None` for a meeting with no
/// call, such as an import.
pub(crate) async fn call_of(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<Option<CallId>> {
    let id = sqlx::query_scalar!(
        "SELECT c.id FROM meetings m
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE m.id = $1",
        meeting.as_uuid(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(id.map(CallId::from_uuid))
}
