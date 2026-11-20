//! The next meeting split off a call. A call's deliberate end can reach the server after the next
//! meeting with the same key began, as after an outage, so that meeting's sessions joined the
//! call. Before the end decides anything, they and their lines move to a call of their own, so
//! each meeting's input holds only its own lines.
//!
//! A drop end splits nothing: after a reload the new tab is the same meeting.

use std::str::FromStr;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEvent, CallLimits, CallSession, CallSignal, PipelineVersion, SourceKind,
    latest_session_end,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{end, sessions};
use crate::Result;

/// Moves every session of `call_row` whose first line came after its deliberate end at
/// `ended_at`, with their lines, to a new call.
///
/// The new call starts `Detected` at their first line and is heard at their newest line. When
/// every moved session has ended, it ends with their newest end, which queues its first job.
/// When `current`, the old call, has ended already, its input is submitted again without the
/// moved lines.
pub(super) async fn split_next_meeting(
    connection: &mut PgConnection,
    call_row: &CallRow,
    current: &Call,
    ended_at: Timestamp,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<()> {
    let call = call_row.call_id();
    let Some(next_meeting) = sessions::started_after(connection, call, ended_at).await? else {
        return Ok(());
    };
    let source = SourceKind::from_str(&call_row.source_kind)?;
    let next = row::insert(
        connection,
        source,
        &call_row.meeting_key,
        call_row.title.as_deref(),
        next_meeting.first_at,
    )
    .await?;
    sessions::move_sessions(
        connection,
        call,
        next.call_id(),
        source,
        &next_meeting.stream_keys,
    )
    .await?;
    let mut events = vec![CallEvent::Heard {
        signal: CallSignal::Health,
        at: next_meeting.last_at,
    }];
    events.extend(
        every_end(&next_meeting.sessions)
            .and_then(|ends| latest_session_end(&ends))
            .and_then(|(reason, at)| CallEvent::session_end(reason, at)),
    );
    let mut state = next.call()?;
    for event in &events {
        // `Detected` takes a heard line, and a heard call takes a session end: a refusal is a
        // bug in the table, so it fails the write.
        state = row::apply(connection, &next, &state, event, None, version, limits).await??;
    }
    match current {
        Call::Ended { .. } => end::queue_first_job(connection, call_row, version).await,
        Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => Ok(()),
    }
}

/// Each session's end, when every session has ended. One attached session keeps the meeting
/// open.
fn every_end(moved: &[CallSession]) -> Option<Vec<(lifefs_core::CallEndReason, Timestamp)>> {
    moved
        .iter()
        .map(|session| match *session {
            CallSession::Ended { reason, at } => Some((reason, at)),
            CallSession::Attached => None,
        })
        .collect()
}
