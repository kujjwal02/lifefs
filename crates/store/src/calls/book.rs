//! Which call a new line belongs to, and which events it sends there.
//!
//! - A linked session's line goes to its call while the call is open.
//! - A linked session's line on an ended call is a late line. One said before a source end or a
//!   Stop joins that call's input. Any other rejoins the call when `step` allows it (within
//!   `REJOIN_WINDOW`, not after `user_stopped`). When `step` refuses, a line with speech or a
//!   resume opens a new call and moves the session there; a pause, end or health line stays with
//!   the ended call. So no stored speech is left outside a call.
//! - An unlinked session's `Opened` line joins the newest call with its meeting key while that
//!   call is open, rejoins it within `REJOIN_WINDOW` after its end, and opens a new call when
//!   `step` refuses the rejoin.
//! - An unlinked session whose first stored line is not `Opened` opens a call keyed by the
//!   session itself, since the line carries no meeting key.
//! - A session's end ends its call only when no other session of the call is attached and heard
//!   of lately: two tabs on one meeting share a call.

use jiff::Timestamp;
use lifefs_core::{Call, CallEndReason, CallEvent, CallSignal, ObservationId, PipelineVersion};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::{CallIntake, CallLine, end, sessions};
use crate::{NewObservation, Result};

/// One stored line on its way to a call.
pub(super) struct Arrival<'line> {
    pub new: &'line NewObservation,
    pub intake: &'line CallIntake,
    pub observation: ObservationId,
    pub version: &'line PipelineVersion,
}

pub(super) async fn route(connection: &mut PgConnection, arrival: &Arrival<'_>) -> Result<()> {
    let new = arrival.new;
    let linked = row::linked(connection, new.source_kind, &new.stream_key).await?;
    let Some(linked) = linked else {
        let (joined, current) = join_or_open(connection, arrival).await?;
        row::link_session(
            connection,
            new.source_kind,
            &new.stream_key,
            joined.call_id(),
        )
        .await?;
        return step_line(connection, arrival, &joined, current).await;
    };
    match linked.call()? {
        Call::Ended { reason, ended_at } => {
            late_line(connection, arrival, &linked, reason, ended_at).await
        }
        open @ (Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. }) => {
            step_line(connection, arrival, &linked, open).await
        }
    }
}

/// Adds the line to `call_row` and sends its events. A refused event, such as a resume on a call
/// that is not paused, stops the rest and changes nothing.
async fn step_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    mut current: Call,
) -> Result<()> {
    add_line(connection, arrival, call_row).await?;
    for event in events_for(connection, arrival, call_row).await? {
        let moved = row::apply(
            connection,
            call_row,
            &current,
            &event,
            Some(arrival.observation),
            arrival.version,
        )
        .await?;
        match moved {
            Ok(next) => current = next,
            Err(_refused) => break,
        }
    }
    Ok(())
}

async fn late_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let intake = arrival.intake;
    if intake.line == CallLine::Unrecognised {
        return add_line(connection, arrival, ended).await;
    }
    // Said before the tab left or the user stopped, uploaded after: the call's note needs it.
    // An idle end has no such edge, since a backlog upload carries old times by nature.
    if intake.at <= ended_at && reason != CallEndReason::Idle {
        add_line(connection, arrival, ended).await?;
        return end::queue_first_job(connection, ended, arrival.version).await;
    }
    let current = Call::Ended { reason, ended_at };
    let rejoin = CallEvent::Rejoined { at: intake.at };
    let rejoined = row::apply(
        connection,
        ended,
        &current,
        &rejoin,
        Some(arrival.observation),
        arrival.version,
    )
    .await?;
    if let Ok(reopened) = rejoined {
        return step_line(connection, arrival, ended, reopened).await;
    }
    if !opens_call_late(&intake.line) {
        return add_line(connection, arrival, ended).await;
    }
    let new = arrival.new;
    let opened = row::insert(
        connection,
        new.source_kind,
        &ended.meeting_key,
        ended.title.as_deref(),
        intake.at,
    )
    .await?;
    sessions::relink(
        connection,
        new.source_kind,
        &new.stream_key,
        opened.call_id(),
    )
    .await?;
    let current = opened.call()?;
    step_line(connection, arrival, &opened, current).await
}

/// Whether a late line the ended call refused starts a new call: it carries speech, or the user
/// resumed. A pause, an end, a health line or a heartbeat carries neither.
const fn opens_call_late(line: &CallLine) -> bool {
    match line {
        CallLine::Opened { .. }
        | CallLine::ResumeRequested
        | CallLine::Heard(CallSignal::Caption | CallSignal::Roster | CallSignal::Chat) => true,
        CallLine::Heard(CallSignal::Health | CallSignal::Heartbeat)
        | CallLine::PauseRequested
        | CallLine::SourceEnded(_)
        | CallLine::UserStopped
        | CallLine::Unrecognised => false,
    }
}

async fn add_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<()> {
    sessions::add_line(
        connection,
        call_row.call_id(),
        arrival.observation,
        arrival.new.source_kind,
        &arrival.new.stream_key,
        &arrival.intake.line,
    )
    .await
}

async fn join_or_open(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
) -> Result<(CallRow, Call)> {
    let (new, intake) = (arrival.new, arrival.intake);
    let CallLine::Opened { meeting_key, title } = &intake.line else {
        return opened(
            row::insert(
                connection,
                new.source_kind,
                &new.stream_key,
                None,
                intake.at,
            )
            .await?,
        );
    };
    let source = new.source_kind;
    if let Some(latest) = row::latest_for_key(connection, source, meeting_key).await? {
        let current = latest.call()?;
        if !matches!(current, Call::Ended { .. }) {
            return Ok((latest, current));
        }
        let rejoin = CallEvent::Rejoined { at: intake.at };
        let rejoined = row::apply(
            connection,
            &latest,
            &current,
            &rejoin,
            Some(arrival.observation),
            arrival.version,
        )
        .await?;
        if let Ok(reopened) = rejoined {
            return Ok((latest, reopened));
        }
    }
    opened(row::insert(connection, source, meeting_key, title.as_deref(), intake.at).await?)
}

fn opened(row: CallRow) -> Result<(CallRow, Call)> {
    let current = row.call()?;
    Ok((row, current))
}

/// The events one line sends to its open call. A session's end sends none while another
/// session still holds the call.
async fn events_for(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<Vec<CallEvent>> {
    let at = arrival.intake.at;
    let event = match &arrival.intake.line {
        CallLine::Opened { .. } => CallEvent::Heard {
            signal: CallSignal::Health,
            at,
        },
        CallLine::Heard(signal) => CallEvent::Heard {
            signal: *signal,
            at,
        },
        CallLine::PauseRequested => CallEvent::PauseRequested { at },
        CallLine::ResumeRequested => CallEvent::ResumeRequested { at },
        CallLine::SourceEnded(reason) => {
            let new = arrival.new;
            let is_held = sessions::has_other_live_session(
                connection,
                call_row.call_id(),
                new.source_kind,
                &new.stream_key,
            )
            .await?;
            if is_held {
                return Ok(Vec::new());
            }
            CallEvent::SourceEnded {
                reason: *reason,
                at,
            }
        }
        CallLine::UserStopped => CallEvent::UserStopped { at },
        CallLine::Unrecognised => return Ok(Vec::new()),
    };
    Ok(vec![event])
}
