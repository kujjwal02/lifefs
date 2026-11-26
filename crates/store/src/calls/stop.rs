//! A user Stop (decision 104), from the menu or a tab's popup. It ends the call it names, and
//! each call a session of that call is in now that started before the Stop: a split before the
//! Stop, or one the Stop made, moved the live tab or huddle into the next meeting, and the Stop
//! applies to the call the session is in, open or ended. A call that ended for another reason
//! takes the Stop at its own end time, or at the Stop's time for a drop end inside the rejoin
//! window, so the withheld text and the Mac's stop rule apply to it.
//!
//! The first Stop of a call wins. A later Stop leaves the call as it is and stops, at its own
//! time, each next call that started before the first Stop and still runs. A call that started
//! after the first Stop is a popup Resume's or a new meeting's, and no Stop of the stopped call
//! ends it. The first Stop's instant is its `user_stopped` move's time, not the end time a call
//! that had ended keeps.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallEventKind, CallId, CallLimits, CallLine, ClosedSet as _,
    PipelineVersion, SourceKind,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{CallRecord, read, sessions, split};
use crate::{Error, Result, clock};

/// When a Stop pressed at `pressed_at` takes effect on `row`: the press, capped at the database
/// clock `now` and floored at the call's start. A press before the start is clock skew between
/// the client and the server, since the client saw the call or its session capture at the press.
pub(super) fn stop_time(row: &CallRow, pressed_at: Timestamp, now: Timestamp) -> Result<Timestamp> {
    let started_at = clock::from_db(row.started_at, "started_at")?;
    Ok(pressed_at.min(now).max(started_at))
}

/// Stops `row` at `at`, then each call one of its sessions is in now. Returns the record
/// of `row`, with every session the Stop ended in any of those calls, so the caller relays the
/// Stop to each.
pub(super) async fn stop_with_next(
    connection: &mut PgConnection,
    row: &CallRow,
    at: Timestamp,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<CallRecord> {
    let named = stop_one(connection, row, at, version, limits).await?;
    let mut record = named.record;
    let next_sessions = stop_calls(
        connection,
        row.call_id(),
        named.next_calls,
        named.at,
        version,
        limits,
    )
    .await?;
    record.session_ids.extend(next_sessions);
    record.session_ids.sort();
    record.session_ids.dedup();
    Ok(record)
}

/// The sessions of `row` before a popup Stop's end path splits it, for the Stop to follow into
/// the next meeting. Empty for any other line.
pub(super) async fn held_before_popup_stop(
    connection: &mut PgConnection,
    line: &CallLine,
    row: &CallRow,
) -> Result<Vec<String>> {
    match line {
        CallLine::UserStopped => Ok(read::record(connection, row.call_id()).await?.session_ids),
        CallLine::Opened { .. }
        | CallLine::Heard(_)
        | CallLine::PauseRequested
        | CallLine::ResumeRequested
        | CallLine::SourceEnded(_)
        | CallLine::Titled { .. }
        | CallLine::Unrecognised => Ok(Vec::new()),
    }
}

/// After a tab's popup Stop ended `row`, by its own line or by settling a drop end: its other
/// sessions take the Stop, and each call one of its sessions is in now is stopped, as the menu's
/// Stop does. The Mac reads each end and stops its capture. Any other end changes nothing.
pub(super) async fn after_popup_stop(
    connection: &mut PgConnection,
    row: &CallRow,
    source: SourceKind,
    held_before: &[String],
    ended: &Call,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<()> {
    let at = match ended {
        Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        } => *ended_at,
        Call::Ended { .. }
        | Call::Detected { .. }
        | Call::Recording { .. }
        | Call::Paused { .. } => {
            return Ok(());
        }
    };
    let id = row.call_id();
    sessions::stop_sessions_after_user_stop(connection, id, source, ended).await?;
    let stop_at = first_stop_at(connection, id, at).await?;
    let next_calls =
        calls_holding_sessions_of(connection, id, source, held_before, stop_at).await?;
    stop_calls(connection, id, next_calls, stop_at, version, limits).await?;
    Ok(())
}

/// The instant of the call's first user Stop: its `user_stopped` move's own time, the press or
/// the Stop line, not the end time a call that had ended keeps. `ended_at` for a call with no
/// such move.
async fn first_stop_at(
    connection: &mut PgConnection,
    call: CallId,
    ended_at: Timestamp,
) -> Result<Timestamp> {
    let first = sqlx::query_scalar!(
        "SELECT min(at) FROM call_transitions WHERE call_id = $1 AND cause = $2",
        call.as_uuid(),
        CallEventKind::UserStopped.as_str(),
    )
    .fetch_one(connection)
    .await?;
    first.map_or(Ok(ended_at), |first| clock::from_db(first, "at"))
}

/// Stops each call in `waiting` at `at`, and the calls their sessions are in now. Returns every
/// session the Stops ended.
async fn stop_calls(
    connection: &mut PgConnection,
    first: CallId,
    mut waiting: Vec<CallId>,
    at: Timestamp,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<Vec<String>> {
    let mut stopped = vec![first];
    let mut session_ids = Vec::new();
    while let Some(next) = waiting.pop() {
        if stopped.contains(&next) {
            continue;
        }
        stopped.push(next);
        let next_row = row::by_id(connection, next)
            .await?
            .ok_or(Error::CallNotFound(next))?;
        let next_stop = stop_one(connection, &next_row, at, version, limits).await?;
        session_ids.extend(next_stop.record.session_ids);
        waiting.extend(next_stop.next_calls);
    }
    Ok(session_ids)
}

/// One call after the Stop, the calls its sessions are in now, and the Stop's time that holds
/// for them.
struct StoppedCall {
    record: CallRecord,
    next_calls: Vec<CallId>,
    at: Timestamp,
}

/// Stops one call. A call the user stopped before keeps its first Stop, and leads to the calls
/// its sessions are in now that started before that Stop.
async fn stop_one(
    connection: &mut PgConnection,
    row: &CallRow,
    at: Timestamp,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<StoppedCall> {
    let id = row.call_id();
    let source = row.source_kind.parse::<SourceKind>()?;
    let current = match row.call()? {
        Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        } => {
            // The first Stop bounds the next calls, so a popup Resume's call stays open. A next
            // call the first left running stops at this Stop, the time the Mac cuts it at.
            let first_at = first_stop_at(connection, id, ended_at).await?;
            return Ok(StoppedCall {
                record: read::record(connection, id).await?,
                next_calls: calls_holding_sessions_of(connection, id, source, &[], first_at)
                    .await?,
                at,
            });
        }
        current @ (Call::Detected { .. }
        | Call::Recording { .. }
        | Call::Paused { .. }
        | Call::Ended { .. }) => current,
    };
    // Read before the split: a session it moves to the next meeting is still this call's here.
    let held_before = read::record(connection, id).await?.session_ids;
    let current = split::split_next_meeting(connection, row, current, version, limits).await?;
    let stopped = row::apply(
        connection,
        row,
        &current,
        &CallEvent::UserStopped { at },
        None,
        version,
        limits,
    )
    .await??;
    // Read before the sessions take the stop: their move ends their attachment.
    let record = read::record(connection, id).await?;
    sessions::stop_sessions_after_user_stop(connection, id, source, &stopped).await?;
    let next_calls = calls_holding_sessions_of(connection, id, source, &held_before, at).await?;
    Ok(StoppedCall {
        record,
        next_calls,
        at,
    })
}

/// The calls other than `call`, started before `stopped_at`, that a session of `call` is
/// attached to now: one listed in `held_before`, or one with a line in `call`. An ended call is
/// one too: a call that ended by a drop while its session lives would take the session's later
/// lines.
async fn calls_holding_sessions_of(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    held_before: &[String],
    stopped_at: Timestamp,
) -> Result<Vec<CallId>> {
    let ids = sqlx::query_scalar!(
        r#"SELECT DISTINCT s.call_id AS "call_id!" FROM call_sessions s
           JOIN calls c ON c.id = s.call_id
           WHERE s.source_kind = $2 AND s.state = 'attached' AND s.call_id <> $1
             AND c.started_at < $4
             AND (s.stream_key = ANY($3) OR EXISTS (
                  SELECT 1 FROM call_lines l
                  JOIN observations o ON o.id = l.observation_id
                  WHERE l.call_id = $1 AND o.source_id = s.source_kind
                    AND o.stream_key = s.stream_key))"#,
        call.as_uuid(),
        source.as_str(),
        held_before,
        clock::to_db(stopped_at, "stopped_at")?,
    )
    .fetch_all(connection)
    .await?;
    Ok(ids.into_iter().map(CallId::from_uuid).collect())
}
