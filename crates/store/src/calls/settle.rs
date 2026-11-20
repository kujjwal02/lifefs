//! How a call's end is decided from its sessions' ends, and how a drop end settles to a more
//! precise one (decision 55). Every session end is stored with its capture time; the call takes
//! the newest one once no sibling holds the call, and core's `step` refuses a settle that is not
//! more precise, so the order the ends arrive in does not matter.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, CallSignal, CallTransitionError, EndKind,
    PipelineVersion, idle_settle_end, latest_session_end,
};
use sqlx::PgConnection;

use super::book::Arrival;
use super::row::{self, CallRow};
use super::{RefusedSettle, sessions};
use crate::Result;

/// A session end line on an ended call: settles the call's drop end to the newest stored session
/// end when it is more precise and no sibling held the call then. `step` refuses everything else,
/// and a refusal changes nothing; it comes back for the log.
pub(super) async fn settle_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    current: Call,
) -> Result<Option<RefusedSettle>> {
    let Some(event) = session_end(connection, arrival, ended)
        .await?
        .and_then(|(reason, at)| CallEvent::session_end(reason, at))
    else {
        return Ok(None);
    };
    let settled = row::apply(
        connection,
        ended,
        &current,
        &event,
        Some(arrival.observation),
        arrival.version,
        arrival.limits,
    )
    .await?;
    Ok(refused(ended, settled))
}

/// After the sweep ended `call_row` idle: settles the guess to the end core's `idle_settle_end`
/// picks, such as a `left` held back while a sibling that had already died held the call.
pub(super) async fn settle_idle_end(
    connection: &mut PgConnection,
    call_row: &CallRow,
    current: &Call,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<Option<RefusedSettle>> {
    let call = call_row.call_id();
    let ends = sessions::ends_of(connection, call).await?;
    let unended_last_lines = sessions::unended_last_lines(connection, call).await?;
    let Some(event) = idle_settle_end(&ends, &unended_last_lines)
        .and_then(|(reason, at)| CallEvent::session_end(reason, at))
    else {
        return Ok(None);
    };
    let settled = row::apply(connection, call_row, current, &event, None, version, limits).await?;
    Ok(refused(call_row, settled))
}

/// A session end line on an open call: the event that ends the call, or none while another
/// session holds it. Before a deliberate end, the sessions that started after it move to a new
/// call ([`split_next_meeting`]), so the end's meeting input holds only its own meeting.
pub(super) async fn end_open_call(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<Option<CallEvent>> {
    let Some((reason, ended_at)) = session_end(connection, arrival, call_row).await? else {
        return Ok(None);
    };
    match reason.end_kind() {
        EndKind::Deliberate => {
            split_next_meeting(connection, arrival, call_row, ended_at).await?;
        }
        EndKind::Drop => {}
    }
    Ok(CallEvent::session_end(reason, ended_at))
}

/// The sessions of `call_row` that started after its deliberate end at `ended_at` are the next
/// meeting with the same key: an outage held the end back, so they joined this call. They and
/// their lines move to a new call. A drop end keeps them: after a reload the new tab is the same
/// meeting.
///
/// The new call starts `Detected` at their first line and is heard at their newest line. It shows
/// `Recording` again at its next caption.
async fn split_next_meeting(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    ended_at: Timestamp,
) -> Result<()> {
    let call = call_row.call_id();
    let Some(next_meeting) = sessions::started_after(connection, call, ended_at).await? else {
        return Ok(());
    };
    let source = arrival.new.source_kind;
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
    let heard = CallEvent::Heard {
        signal: CallSignal::Health,
        at: next_meeting.last_at,
    };
    let heard_at_last_line = row::apply(
        connection,
        &next,
        &next.call()?,
        &heard,
        None,
        arrival.version,
        arrival.limits,
    )
    .await?;
    match heard_at_last_line {
        // A heard line on a `Detected` call is always legal; a refusal would leave the call
        // detected at its first line, which is still right.
        Ok(_) | Err(_) => Ok(()),
    }
}

/// The end a session's end gives its call: the newest stored session end, unless another
/// session held the call at this end's time. The session's end itself is stored with its line.
async fn session_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<Option<(CallEndReason, Timestamp)>> {
    let (new, at) = (arrival.new, arrival.intake.at);
    let is_held = sessions::has_other_live_session(
        connection,
        call_row.call_id(),
        new.source_kind,
        &new.stream_key,
        at,
        arrival.limits.sibling_live_window(),
    )
    .await?;
    if is_held {
        return Ok(None);
    }
    let ends = sessions::ends_of(connection, call_row.call_id()).await?;
    Ok(latest_session_end(&ends))
}

fn refused(
    call_row: &CallRow,
    settled: std::result::Result<Call, CallTransitionError>,
) -> Option<RefusedSettle> {
    settled.err().map(|error| RefusedSettle {
        call: call_row.call_id(),
        error,
    })
}
