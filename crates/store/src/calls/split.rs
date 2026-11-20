//! The next meeting split off a call. A call's deliberate end can reach the server after the next
//! meeting with the same key began, as after an outage, so that meeting's sessions joined the
//! call. Core's `meeting_boundary` finds where it starts; its sessions and their lines move to a
//! call of their own, so each meeting's input holds only its own lines.
//!
//! Every path that ends a call runs this first: a session's end line, open or late, the idle
//! sweep and a start after silence.

use std::str::FromStr;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, CallSession, CallSignal, PipelineVersion,
    SessionSpan, SourceKind, latest_session_end, meeting_boundary,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{end, sessions};
use crate::{Error, Result};

/// Splits the next meeting off `call_row`, whose state is `current`, and returns its state after.
///
/// The new call starts `Detected` at the next meeting's first line and is heard at its newest
/// line. When every moved session has ended with an end a session says, the new call ends with
/// the newest one, which queues its first job. The old call takes `NextMeetingSplit` at its own
/// newest line; when it had ended, its input is submitted again without the moved lines.
pub(super) async fn split_next_meeting(
    connection: &mut PgConnection,
    call_row: &CallRow,
    current: Call,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<Call> {
    let call = call_row.call_id();
    let spans = sessions::spans(connection, call).await?;
    let all: Vec<SessionSpan> = spans.iter().map(|(_, span)| *span).collect();
    let Some(boundary) = meeting_boundary(&all) else {
        return Ok(current);
    };
    let next_meeting: Vec<&(String, SessionSpan)> = spans
        .iter()
        .filter(|(_, span)| span.first_line_at > boundary)
        .collect();
    let (Some(first_at), Some(last_at)) = (
        next_meeting
            .iter()
            .map(|(_, span)| span.first_line_at)
            .min(),
        next_meeting.iter().map(|(_, span)| span.last_line_at).max(),
    ) else {
        return Ok(current);
    };
    open_next_call(
        connection,
        call_row,
        &next_meeting,
        (first_at, last_at),
        version,
        limits,
    )
    .await?;
    let last_line_at = sessions::last_line_at(connection, call)
        .await?
        .ok_or(Error::Corrupt {
            field: "call_lines.call_id",
        })?;
    let split = CallEvent::NextMeetingSplit { last_line_at };
    let after = row::apply(
        connection, call_row, &current, &split, None, version, limits,
    )
    .await??;
    match after {
        Call::Ended { .. } => end::queue_first_job(connection, call_row, version).await?,
        Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => {}
    }
    Ok(after)
}

/// The next meeting's own call: `Detected` at its first line, heard at its newest, and ended
/// with its sessions' newest end when they all ended.
async fn open_next_call(
    connection: &mut PgConnection,
    call_row: &CallRow,
    next_meeting: &[&(String, SessionSpan)],
    (first_at, last_at): (Timestamp, Timestamp),
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<()> {
    let source = SourceKind::from_str(&call_row.source_kind)?;
    let next = row::insert(
        connection,
        source,
        &call_row.meeting_key,
        call_row.title.as_deref(),
        first_at,
    )
    .await?;
    let stream_keys: Vec<String> = next_meeting.iter().map(|(key, _)| key.clone()).collect();
    sessions::move_sessions(
        connection,
        call_row.call_id(),
        next.call_id(),
        source,
        &stream_keys,
    )
    .await?;
    let moved: Vec<CallSession> = next_meeting.iter().map(|(_, span)| span.session).collect();
    let mut events = vec![CallEvent::Heard {
        signal: CallSignal::Health,
        at: last_at,
    }];
    events.extend(
        every_end(&moved)
            .and_then(|ends| latest_session_end(&ends))
            .and_then(|(reason, at)| CallEvent::session_end(reason, at)),
    );
    let mut next_state = next.call()?;
    for event in &events {
        // `Detected` takes a heard line, and a heard call takes a session end: a refusal is a
        // bug in the table, so it fails the write.
        next_state =
            row::apply(connection, &next, &next_state, event, None, version, limits).await??;
    }
    Ok(())
}

/// Each session's end, when every session has ended. One attached session keeps the meeting
/// open. An `idle` end, which the server gave a session silent through a drop, ends no call
/// here; the sweep ends the new call.
fn every_end(moved: &[CallSession]) -> Option<Vec<(CallEndReason, Timestamp)>> {
    moved
        .iter()
        .map(|session| match *session {
            CallSession::Ended { reason, at } => Some((reason, at)),
            CallSession::Attached => None,
        })
        .collect()
}
