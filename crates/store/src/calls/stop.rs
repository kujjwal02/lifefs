//! A user Stop (decision 101). It ends the call it names, and each call a session of that call
//! is in now: a split before the Stop, or one the Stop made, moved the live tab or huddle into
//! the next meeting, and the Stop applies to the call the session is in, open or ended. A call
//! that ended for another reason takes the Stop at its own end time, or at the Stop's time for
//! a drop end inside the rejoin window, so the withheld text and the Mac's stop rule apply to
//! it. A second Stop changes nothing: after the first, a popup Resume may move a
//! session into a new call, and a retried or stale Stop must not end that call.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallId, CallLimits, ClosedSet as _, PipelineVersion, SourceKind,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{CallRecord, read, sessions, split};
use crate::{Error, Result};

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
    let mut stopped = vec![row.call_id()];
    let mut waiting = named.next_calls;
    while let Some(next) = waiting.pop() {
        if stopped.contains(&next) {
            continue;
        }
        stopped.push(next);
        let next_row = row::by_id(connection, next)
            .await?
            .ok_or(Error::CallNotFound(next))?;
        let next_stop = stop_one(connection, &next_row, at, version, limits).await?;
        record.session_ids.extend(next_stop.record.session_ids);
        waiting.extend(next_stop.next_calls);
    }
    record.session_ids.sort();
    record.session_ids.dedup();
    Ok(record)
}

/// One call after the Stop, and the calls its sessions are in now.
struct StoppedCall {
    record: CallRecord,
    next_calls: Vec<CallId>,
}

/// Stops one call. A call the user stopped before keeps its first Stop and leads nowhere.
async fn stop_one(
    connection: &mut PgConnection,
    row: &CallRow,
    at: Timestamp,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<StoppedCall> {
    let id = row.call_id();
    let current = match row.call()? {
        Call::Ended {
            reason: CallEndReason::UserStopped,
            ..
        } => {
            return Ok(StoppedCall {
                record: read::record(connection, id).await?,
                next_calls: Vec::new(),
            });
        }
        current @ (Call::Detected { .. }
        | Call::Recording { .. }
        | Call::Paused { .. }
        | Call::Ended { .. }) => current,
    };
    let source = row.source_kind.parse::<SourceKind>()?;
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
    let next_calls = calls_holding_sessions_of(connection, id, source, &held_before).await?;
    Ok(StoppedCall { record, next_calls })
}

/// The calls other than `call` that a session of `call` is attached to now: one listed in
/// `held_before`, or one with a line in `call`. An ended call is one too: a call that ended by a
/// drop while its session lives would take the session's later lines.
async fn calls_holding_sessions_of(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    held_before: &[String],
) -> Result<Vec<CallId>> {
    let ids = sqlx::query_scalar!(
        r#"SELECT DISTINCT s.call_id AS "call_id!" FROM call_sessions s
           WHERE s.source_kind = $2 AND s.state = 'attached' AND s.call_id <> $1
             AND (s.stream_key = ANY($3) OR EXISTS (
                  SELECT 1 FROM call_lines l
                  JOIN observations o ON o.id = l.observation_id
                  WHERE l.call_id = $1 AND o.source_id = s.source_kind
                    AND o.stream_key = s.stream_key))"#,
        call.as_uuid(),
        source.as_str(),
        held_before,
    )
    .fetch_all(connection)
    .await?;
    Ok(ids.into_iter().map(CallId::from_uuid).collect())
}
