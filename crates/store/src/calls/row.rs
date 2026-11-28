//! A `calls` row to and from core's `Call`, and the one write path: `core::call::step`, then the
//! row update, a `call_transitions` row when the state name changed, an end settled or a split
//! happened, and the first job when the call ended. All in the caller's transaction, under the call book lock.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEvent, CallId, CallLimits, CallTransitionError, ClosedSet, ObservationId,
    PipelineVersion, SourceKind, call::step,
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::end;
use crate::call_audio::{CallSpanChange, OwnJob, Span, SpanBefore, after_call_span_change};
use crate::{Result, clock};

#[derive(Debug)]
pub(crate) struct CallRow {
    pub id: Uuid,
    pub source_kind: String,
    pub meeting_key: String,
    pub title: Option<String>,
    pub call: serde_json::Value,
    pub started_at: OffsetDateTime,
}

impl CallRow {
    pub fn call(&self) -> Result<Call> {
        Ok(serde_json::from_value(self.call.clone())?)
    }

    pub fn call_id(&self) -> CallId {
        CallId::from_uuid(self.id)
    }
}

pub(crate) async fn by_id(connection: &mut PgConnection, id: CallId) -> Result<Option<CallRow>> {
    Ok(sqlx::query_as!(
        CallRow,
        "SELECT id, source_kind, meeting_key, title, call, started_at FROM calls WHERE id = $1 FOR UPDATE",
        id.as_uuid(),
    )
    .fetch_optional(connection)
    .await?)
}

/// The call a session is linked to.
pub(crate) async fn linked(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
) -> Result<Option<CallRow>> {
    Ok(sqlx::query_as!(
        CallRow,
        "SELECT c.id, c.source_kind, c.meeting_key, c.title, c.call, c.started_at
         FROM call_sessions s JOIN calls c ON c.id = s.call_id
         WHERE s.source_kind = $1 AND s.stream_key = $2
         FOR UPDATE OF c",
        source.as_str(),
        stream_key,
    )
    .fetch_optional(connection)
    .await?)
}

/// The call that held the session's lines at `pressed_at`: the newest call with a line of the
/// session that started at or before it. A split or a Resume may have moved the session into a
/// later call since, which this skips. When every call of the session started after the press
/// (the clocks of the Mac and the server differ), its first call. `None` before its first line.
pub(crate) async fn held_at(
    connection: &mut PgConnection,
    (source, stream_key): (SourceKind, &str),
    pressed_at: Timestamp,
) -> Result<Option<CallRow>> {
    let pressed_at = clock::to_db(pressed_at, "stopped_at")?;
    Ok(sqlx::query_as!(
        CallRow,
        "SELECT c.id, c.source_kind, c.meeting_key, c.title, c.call, c.started_at
         FROM calls c
         WHERE c.id IN (
             SELECT l.call_id FROM call_lines l JOIN observations o ON o.id = l.observation_id
             WHERE o.source_id = $1 AND o.stream_key = $2)
         ORDER BY c.started_at <= $3 DESC,
                  CASE WHEN c.started_at <= $3 THEN c.started_at END DESC,
                  c.started_at, c.id
         LIMIT 1 FOR UPDATE OF c",
        source.as_str(),
        stream_key,
        pressed_at,
    )
    .fetch_optional(connection)
    .await?)
}

/// The id of the call a session is linked to. `None` before its first line.
pub(crate) async fn linked_call(
    connection: &mut PgConnection,
    (source, stream_key): (SourceKind, &str),
) -> Result<Option<CallId>> {
    let call = sqlx::query_scalar!(
        "SELECT call_id FROM call_sessions WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
    )
    .fetch_optional(connection)
    .await?;
    Ok(call.map(CallId::from_uuid))
}

/// The newest call with this meeting key: the one a new session may join or rejoin.
pub(crate) async fn latest_for_key(
    connection: &mut PgConnection,
    source: SourceKind,
    meeting_key: &str,
) -> Result<Option<CallRow>> {
    Ok(sqlx::query_as!(
        CallRow,
        "SELECT id, source_kind, meeting_key, title, call, started_at FROM calls
         WHERE source_kind = $1 AND meeting_key = $2
         ORDER BY started_at DESC, id DESC LIMIT 1 FOR UPDATE",
        source.as_str(),
        meeting_key,
    )
    .fetch_optional(connection)
    .await?)
}

/// An open call and when the server last received a line for it.
pub(crate) struct OpenCall {
    pub row: CallRow,
    pub last_received_at: Timestamp,
}

/// Every open call, with the receive time of its newest line on the database clock, read in the
/// caller's transaction.
pub(crate) async fn open(connection: &mut PgConnection) -> Result<Vec<OpenCall>> {
    let rows = sqlx::query!(
        r#"SELECT c.id, c.source_kind, c.meeting_key, c.title, c.call, c.started_at,
                  coalesce((SELECT max(o.received_at) FROM call_lines l
                            JOIN observations o ON o.id = l.observation_id
                            WHERE l.call_id = c.id), c.updated_at) AS "last_received_at!"
           FROM calls c WHERE c.state <> 'ended'
           ORDER BY c.started_at, c.id FOR UPDATE OF c"#,
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|found| {
            Ok(OpenCall {
                last_received_at: clock::from_db(found.last_received_at, "last_received_at")?,
                row: CallRow {
                    id: found.id,
                    source_kind: found.source_kind,
                    meeting_key: found.meeting_key,
                    title: found.title,
                    call: found.call,
                    started_at: found.started_at,
                },
            })
        })
        .collect()
}

/// A new call in `Detected`. Not a transition: no state came before it, as an imported job.
/// Call audio lines of its key may belong to it now.
pub(crate) async fn insert(
    connection: &mut PgConnection,
    source: SourceKind,
    meeting_key: &str,
    title: Option<&str>,
    at: Timestamp,
) -> Result<CallRow> {
    let call = Call::detected(at);
    let started_at = clock::to_db(at, "started_at")?;
    let inserted = sqlx::query_as!(
        CallRow,
        "INSERT INTO calls (id, source_kind, meeting_key, title, state, call, started_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, source_kind, meeting_key, title, call, started_at",
        CallId::mint().as_uuid(),
        source.as_str(),
        meeting_key,
        title,
        call.kind().as_str(),
        serde_json::to_value(&call)?,
        started_at,
    )
    .fetch_one(&mut *connection)
    .await?;
    let opened = CallSpanChange {
        call: inserted.call_id(),
        before: SpanBefore::Opened,
        own_job: OwnJob::NotQueued,
    };
    after_call_span_change(connection, meeting_key, &opened).await?;
    Ok(inserted)
}

pub(crate) async fn link_session(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    call: CallId,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO call_sessions (source_kind, stream_key, call_id) VALUES ($1, $2, $3)",
        source.as_str(),
        stream_key,
        call.as_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Steps `current`, the row's state as the caller last wrote it, with `event`. A refusal writes
/// nothing and comes back as the inner `Err`, for the caller to judge.
pub(crate) async fn apply(
    connection: &mut PgConnection,
    row: &CallRow,
    current: &Call,
    event: &CallEvent,
    observation: Option<ObservationId>,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<std::result::Result<Call, CallTransitionError>> {
    let next = match step(current, event, limits) {
        Ok(next) => next,
        Err(refused) => return Ok(Err(refused)),
    };
    sqlx::query!(
        "UPDATE calls SET state = $2, call = $3, updated_at = now() WHERE id = $1",
        row.id,
        next.kind().as_str(),
        serde_json::to_value(&next)?,
    )
    .execute(&mut *connection)
    .await?;
    // A settled end keeps the state name and changes the reason, so it is a transition too.
    let is_end_settled = matches!((current, &next), (Call::Ended { .. }, Call::Ended { .. }));
    // A split changes no state name either, and is the only trace of why the next call exists.
    let is_split = matches!(event, CallEvent::NextMeetingSplit { .. });
    if next.kind() != current.kind() || is_end_settled || is_split {
        record_transition(connection, row, current, &next, event, observation).await?;
    }
    let has_ended = matches!(next, Call::Ended { .. }) && !matches!(current, Call::Ended { .. });
    if has_ended {
        end::queue_first_job(connection, row, version).await?;
    }
    move_lines(connection, row, current, &next).await?;
    Ok(Ok(next))
}

/// Moves the call audio lines a change of the call's span moved to or from it.
async fn move_lines(
    connection: &mut PgConnection,
    row: &CallRow,
    current: &Call,
    next: &Call,
) -> Result<()> {
    let started_at = clock::from_db(row.started_at, "started_at")?;
    let (span_before, span_after) = (
        Span::of_call(started_at, current),
        Span::of_call(started_at, next),
    );
    if span_before == span_after {
        return Ok(());
    }
    // An end queued the first job in `apply`; a reopened call queues one when it ends again.
    let is_open_changed = span_before.ended_at.is_some() != span_after.ended_at.is_some();
    let moved = CallSpanChange {
        call: row.call_id(),
        before: SpanBefore::Was(span_before),
        own_job: if is_open_changed {
            OwnJob::Queued
        } else {
            OwnJob::NotQueued
        },
    };
    after_call_span_change(connection, &row.meeting_key, &moved).await
}

async fn record_transition(
    connection: &mut PgConnection,
    row: &CallRow,
    current: &Call,
    next: &Call,
    event: &CallEvent,
    observation: Option<ObservationId>,
) -> Result<()> {
    let at = clock::to_db(event_at(event), "at")?;
    sqlx::query!(
        "INSERT INTO call_transitions (call_id, at, from_state, to_state, cause, event,
                                       observation_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        row.id,
        at,
        current.kind().as_str(),
        next.kind().as_str(),
        event.kind().as_str(),
        serde_json::to_value(event)?,
        observation.map(ObservationId::as_uuid),
    )
    .execute(connection)
    .await?;
    Ok(())
}

fn event_at(event: &CallEvent) -> Timestamp {
    match event {
        CallEvent::Heard { at, .. }
        | CallEvent::PauseRequested { at }
        | CallEvent::ResumeRequested { at }
        | CallEvent::SourceEnded { at, .. }
        | CallEvent::IdleChecked { at, .. }
        | CallEvent::UserStopped { at }
        | CallEvent::Rejoined { at }
        | CallEvent::SessionStartedAfterSilence { at } => *at,
        // The split happens on the server's clock; its trace sits at the call's own last line.
        CallEvent::NextMeetingSplit { last_line_at } => *last_line_at,
    }
}
