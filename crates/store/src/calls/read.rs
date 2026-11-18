//! Read side of the call book, for the tray, the inspector and the CLI.

use lifefs_core::{Call, ClosedSet, MeetingId, ObservationId, SourceKind};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{CallId, CallRecord, CallTransitionRecord};
use crate::{Error, Result, clock};

const MAX_RECENT_CALLS: u32 = 100;

/// How far a call's note got, from its meeting's job rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteProgress {
    /// The call has not ended, so no job exists yet.
    CallOpen,
    /// Jobs are queued, running or waiting to retry.
    Writing,
    /// The render job succeeded.
    Ready,
    /// A job failed and waits for a retry by hand.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentCall {
    pub record: CallRecord,
    /// `None` until the call first ends.
    pub meeting: Option<MeetingId>,
    pub note: NoteProgress,
}

struct RecordRow {
    id: Uuid,
    source_kind: String,
    title: Option<String>,
    call: serde_json::Value,
    started_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    session_id: String,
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
                      (SELECT s.stream_key FROM call_sessions s WHERE s.call_id = c.id
                       ORDER BY s.linked_at DESC, s.stream_key DESC LIMIT 1) AS "session_id!",
                      (SELECT count(*) FROM call_sessions s
                       JOIN observations o
                         ON o.source_id = s.source_kind AND o.stream_key = s.stream_key
                       WHERE s.call_id = c.id) AS "observation_count!"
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

pub(super) async fn recent(connection: &mut PgConnection, limit: u32) -> Result<Vec<RecentCall>> {
    if limit == 0 || limit > MAX_RECENT_CALLS {
        return Err(Error::Invalid {
            field: "limit",
            reason: "outside 1 to 100",
        });
    }
    let rows = select_records!(
        "ORDER BY c.started_at DESC, c.id DESC LIMIT $1",
        i64::from(limit)
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut calls = Vec::with_capacity(rows.len());
    for row in rows {
        let record = row.record()?;
        let note = note_of(&mut *connection, &record).await?;
        calls.push(note);
    }
    Ok(calls)
}

async fn note_of(connection: &mut PgConnection, record: &CallRecord) -> Result<RecentCall> {
    let jobs = sqlx::query!(
        r#"SELECT m.id,
                  COALESCE(bool_or(j.state = 'failed'), false) AS "has_failed!",
                  COALESCE(bool_or(j.kind = 'render_note' AND j.state = 'succeeded'), false)
                    AS "has_note!"
           FROM meetings m LEFT JOIN jobs j ON j.meeting_id = m.id
           WHERE m.source_id = $1 AND m.stream_key = $2
           GROUP BY m.id"#,
        record.source_kind.as_str(),
        record.id.to_string(),
    )
    .fetch_optional(connection)
    .await?;
    let is_open = !matches!(record.call, Call::Ended { .. });
    let (meeting, note) = match jobs {
        None => (None, NoteProgress::CallOpen),
        Some(jobs) => {
            let note = if is_open {
                NoteProgress::CallOpen
            } else if jobs.has_failed {
                NoteProgress::Failed
            } else if jobs.has_note {
                NoteProgress::Ready
            } else {
                NoteProgress::Writing
            };
            (Some(MeetingId::from_uuid(jobs.id)), note)
        }
    };
    Ok(RecentCall {
        record: record.clone(),
        meeting,
        note,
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
    let rows = sqlx::query!(
        "SELECT at, from_state, to_state, cause, event, observation_id FROM call_transitions
         WHERE call_id = $1 ORDER BY id",
        id.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(CallTransitionRecord {
                at: clock::from_db(row.at, "at")?,
                from: row.from_state.parse()?,
                to: row.to_state.parse()?,
                cause: row.cause.parse()?,
                event: serde_json::from_value(row.event)?,
                observation: row.observation_id.map(ObservationId::from_uuid),
            })
        })
        .collect()
}
