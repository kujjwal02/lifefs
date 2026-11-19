//! How a call's end is decided from its sessions' ends, and how a drop end settles to a more
//! precise one (decision 55). Every session end is stored with its capture time; the call takes
//! the newest one once no sibling holds the call, and core's `step` refuses a settle that is not
//! more precise, so the order the ends arrive in does not matter.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, PipelineVersion, latest_session_end,
};
use sqlx::PgConnection;

use super::book::Arrival;
use super::row::{self, CallRow};
use super::sessions;
use crate::Result;

/// A session end line on an ended call: stores it, and settles the call's drop end to it when it
/// is more precise and no sibling held the call then. `step` refuses everything else, and a
/// refusal changes nothing.
pub(super) async fn settle_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    current: Call,
) -> Result<()> {
    let Some(reason) = arrival.intake.line.session_end_reason() else {
        return Ok(());
    };
    for event in session_end(connection, arrival, ended, reason).await? {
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
        match settled {
            // A refusal is a deliberate end, or one that knows as much: the stored end stands.
            Ok(_) | Err(_) => {}
        }
    }
    Ok(())
}

/// After the sweep ended `call_row` idle: settles the guess to the newest end its sessions
/// reported near the call's last line, such as a `left` held back while a sibling that then died
/// held the call. An end older than the last line by more than the sibling window is from before
/// the meeting went on without it, so the idle guess stands.
pub(super) async fn settle_idle_end(
    connection: &mut PgConnection,
    call_row: &CallRow,
    last_heard_at: Timestamp,
    current: &Call,
    version: &PipelineVersion,
    limits: CallLimits,
) -> Result<()> {
    let since = last_heard_at - limits.sibling_live_window();
    let ends: Vec<_> = sessions::ends_of(connection, call_row.call_id())
        .await?
        .into_iter()
        .filter(|(_, at)| *at >= since)
        .collect();
    let Some(event) =
        latest_session_end(&ends).and_then(|(reason, at)| CallEvent::session_end(reason, at))
    else {
        return Ok(());
    };
    let settled = row::apply(connection, call_row, current, &event, None, version, limits).await?;
    match settled {
        // A refusal leaves the idle end as it is.
        Ok(_) | Err(_) => {}
    }
    Ok(())
}

/// Stores the session's end, then ends the call with the newest stored session end unless
/// another session held the call at this end's time.
pub(super) async fn session_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    reason: CallEndReason,
) -> Result<Vec<CallEvent>> {
    let (new, at) = (arrival.new, arrival.intake.at);
    sessions::set_end(connection, new.source_kind, &new.stream_key, reason, at).await?;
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
        return Ok(Vec::new());
    }
    let ends = sessions::ends_of(connection, call_row.call_id()).await?;
    Ok(latest_session_end(&ends)
        .and_then(|(reason, at)| CallEvent::session_end(reason, at))
        .into_iter()
        .collect())
}
