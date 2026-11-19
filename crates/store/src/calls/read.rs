//! Read side of the call book, for the tray, the inspector and the CLI.

use jiff::Timestamp;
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

/// The `limit` newest calls, each with the meeting its end made, if any.
pub(super) async fn recent(
    connection: &mut PgConnection,
    limit: u32,
) -> Result<Vec<(CallRecord, Option<MeetingId>)>> {
    if limit == 0 || limit > MAX_RECENT_CALLS {
        return Err(Error::Invalid {
            field: "limit",
            reason: "outside 1 to 100",
        });
    }
    let records = select_records!(
        "ORDER BY c.started_at DESC, c.id DESC LIMIT $1",
        i64::from(limit)
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(RecordRow::record)
    .collect::<Result<Vec<_>>>()?;
    // The meeting's stream key is the call id (see `end.rs`).
    let call_ids: Vec<String> = records.iter().map(|record| record.id.to_string()).collect();
    let meetings = sqlx::query!(
        "SELECT id, stream_key FROM meetings
         WHERE source_id IN ('meet', 'slack-huddle') AND stream_key = ANY($1)",
        &call_ids,
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(records
        .into_iter()
        .map(|record| {
            let call_id = record.id.to_string();
            let meeting = meetings
                .iter()
                .find(|meeting| meeting.stream_key == call_id)
                .map(|meeting| MeetingId::from_uuid(meeting.id));
            (record, meeting)
        })
        .collect())
}

/// Joins each call to its meeting's note state. An open call shows as open even when an
/// earlier end already made a note: a rejoin will revise it.
pub(super) fn with_notes(
    calls: Vec<(CallRecord, Option<MeetingId>)>,
    notes: &[(MeetingId, NoteState, Option<Timestamp>)],
    files: &[(MeetingId, String)],
    failed_jobs: &[(MeetingId, i64)],
) -> Vec<RecentCall> {
    calls
        .into_iter()
        .map(|(record, meeting)| {
            let is_open = !matches!(record.call, Call::Ended { .. });
            let note_state = meeting.and_then(|meeting| {
                notes
                    .iter()
                    .find(|(noted, _, _)| *noted == meeting)
                    .map(|(_, state, _)| *state)
            });
            let note = match note_state {
                Some(state) if !is_open => NoteProgress::Note(state),
                Some(_) | None => NoteProgress::CallOpen,
            };
            let of_meeting = |meeting: Option<MeetingId>| meeting.filter(|_| !is_open);
            let note_path = of_meeting(meeting).and_then(|meeting| {
                files
                    .iter()
                    .find(|(filed, _)| *filed == meeting)
                    .map(|(_, path)| path.clone())
            });
            let failed_job_id = match note {
                NoteProgress::Note(NoteState::SummaryFailed | NoteState::NoteFailed) => {
                    of_meeting(meeting).and_then(|meeting| {
                        failed_jobs
                            .iter()
                            .find(|(failed, _)| *failed == meeting)
                            .map(|(_, job)| *job)
                    })
                }
                NoteProgress::CallOpen
                | NoteProgress::Note(
                    NoteState::NoteReady | NoteState::WritingNote | NoteState::TooShort,
                ) => None,
            };
            RecentCall {
                record,
                meeting,
                note,
                note_path,
                failed_job_id,
            }
        })
        .collect()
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
