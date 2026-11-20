//! How a call's end is decided from its sessions' ends, and how a drop end settles to a more
//! precise one (decision 55). Every session end is stored with its capture time; the call takes
//! the newest one once no sibling holds the call, and core's `step` refuses a settle that is not
//! more precise, so the order the ends arrive in does not matter.
//!
//! Every path that can end a call deliberately first splits off the next meeting (`split.rs`).

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, CallTransitionError, EndKind, PipelineVersion,
    idle_settle_end, latest_session_end,
};
use sqlx::PgConnection;

use super::book::Arrival;
use super::row::{self, CallRow};
use super::{RefusedSettle, sessions, split};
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
    let Some(event) = session_end(connection, arrival, ended, &current)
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

/// A call after its idle end settled, and the settle `step` refused, if any.
pub(super) struct IdleSettle {
    pub call: Call,
    pub refused: Option<RefusedSettle>,
}

/// After `call_row` ended idle: settles the guess to the end core's `idle_settle_end` picks, such
/// as a `left` held back while a sibling that had already died held the call. A deliberate
/// newest end first splits off the next meeting.
pub(super) async fn settle_idle_end(
    connection: &mut PgConnection,
    call_row: &CallRow,
    current: Call,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<IdleSettle> {
    let call = call_row.call_id();
    let ends = sessions::ends_of(connection, call).await?;
    if let Some((reason, at)) = latest_session_end(&ends)
        && reason.end_kind() == EndKind::Deliberate
    {
        split::split_next_meeting(connection, call_row, &current, at, version, limits).await?;
    }
    let ends = sessions::ends_of(connection, call).await?;
    let unended_last_lines = sessions::unended_last_lines(connection, call).await?;
    let Some(event) = idle_settle_end(&ends, &unended_last_lines)
        .and_then(|(reason, at)| CallEvent::session_end(reason, at))
    else {
        return Ok(IdleSettle {
            call: current,
            refused: None,
        });
    };
    let settled = row::apply(
        connection, call_row, &current, &event, None, version, limits,
    )
    .await?;
    Ok(match settled {
        Ok(call) => IdleSettle {
            call,
            refused: None,
        },
        Err(error) => IdleSettle {
            call: current,
            refused: Some(RefusedSettle { call, error }),
        },
    })
}

/// A session end line on an open call: the event that ends the call, or none while another
/// session holds it.
pub(super) async fn end_open_call(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    current: &Call,
) -> Result<Option<CallEvent>> {
    Ok(session_end(connection, arrival, call_row, current)
        .await?
        .and_then(|(reason, at)| CallEvent::session_end(reason, at)))
}

/// The end a session's end gives its call: the newest stored session end, unless another
/// session held the call at this end's time. The session's end itself is stored with its line.
/// A deliberate end that is not held ends the meeting, so the next meeting splits off first and
/// its ends do not count.
async fn session_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    current: &Call,
) -> Result<Option<(CallEndReason, Timestamp)>> {
    let (new, intake) = (arrival.new, arrival.intake);
    let call = call_row.call_id();
    let is_held = sessions::has_other_live_session(
        connection,
        call,
        new.source_kind,
        &new.stream_key,
        intake.at,
        arrival.limits.sibling_live_window(),
    )
    .await?;
    if is_held {
        return Ok(None);
    }
    if let Some(reason) = intake.line.session_end_reason()
        && reason.end_kind() == EndKind::Deliberate
    {
        split::split_next_meeting(
            connection,
            call_row,
            current,
            intake.at,
            arrival.version,
            arrival.limits,
        )
        .await?;
    }
    let ends = sessions::ends_of(connection, call).await?;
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
