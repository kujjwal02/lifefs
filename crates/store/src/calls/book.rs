//! Which call a new line belongs to, and which events it sends there.
//!
//! - A linked session's line goes to its call while the call is open.
//! - A linked session's line on an ended call is a late line. Core's `LineClass` decides what
//!   it may do: only speech, a session start or a resume reopens an ended call.
//!   - Said before a source end or a Stop, it joins that call's input. Only speech queues a new
//!     revision. An idle end has no "before": a backlog upload carries old times by nature.
//!   - A `Signal` line (heartbeat, health, pause, Stop, end, unknown) joins the call's record
//!     only, after any end reason.
//!   - A `Titled` line joins the ended call's input and retitles it, after any end reason: it
//!     names what was recorded and adds no content.
//!   - After a deliberate end (decision 55), only a resume opens a new call. Speech joins the
//!     ended call's record: the tab had not yet heard about the end.
//!   - After a drop, the line rejoins the call when `step` allows it (within the rejoin window), or
//!     opens a new call and moves the session there. So no stored speech is left outside a call.
//! - An unlinked session's `Opened` line joins the newest call with its meeting key while that
//!   call is open, such as a second tab on a meeting, paused or not. Otherwise it rejoins a call
//!   that ended in a drop, within the rejoin window, and opens a new call when `step` refuses the rejoin.
//! - An unlinked session whose first stored line is not `Opened` opens a call keyed by the
//!   session itself, since the line carries no meeting key. It stays that titleless call: the
//!   outbox uploads a session's lines in order, so this happens only when the `Opened` line
//!   never reached the server.
//! - A session's end ends its call only when no other session of the call is attached and heard
//!   of lately: two tabs on one meeting share a call.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, CallLine, CallSignal, EndKind, LineClass,
    ObservationId, PipelineVersion,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::sessions::UseInNote;
use super::{CallIntake, end, sessions};
use crate::{NewObservation, Result};

/// One stored line on its way to a call.
pub(super) struct Arrival<'line> {
    pub new: &'line NewObservation,
    pub intake: &'line CallIntake,
    pub observation: ObservationId,
    pub version: &'line PipelineVersion,
    pub limits: CallLimits,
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
    add_line(connection, arrival, call_row, UseInNote::Yes).await?;
    retitle(connection, arrival, call_row).await?;
    for event in events_for(connection, arrival, call_row).await? {
        let moved = row::apply(
            connection,
            call_row,
            &current,
            &event,
            Some(arrival.observation),
            arrival.version,
            arrival.limits,
        )
        .await?;
        match moved {
            Ok(next) => current = next,
            Err(_refused) => break,
        }
    }
    Ok(())
}

/// A `Titled` line replaces the call's title unless a title said later is stored: two tabs or a
/// backlog can deliver them out of order, and the note takes the last one said too.
async fn retitle(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<()> {
    let CallLine::Titled { title } = &arrival.intake.line else {
        return Ok(());
    };
    row::set_title(connection, call_row, title, arrival.intake.at).await
}

async fn late_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let intake = arrival.intake;
    let class = intake.line.class();
    // Said before the tab left or the user stopped, uploaded after: the call's note needs it.
    // An idle end has no such edge, since a backlog upload carries old times by nature. A title
    // names what was recorded and adds no content, so it joins whatever the end and its time:
    // a title withheld during a pause can only be said after the user resumes, which can be
    // after a Stop the tab had not heard of yet.
    let is_title = matches!(intake.line, CallLine::Titled { .. });
    if is_title || (intake.at <= ended_at && reason != CallEndReason::Idle) {
        add_line(connection, arrival, ended, UseInNote::Yes).await?;
        retitle(connection, arrival, ended).await?;
        // The meeting and its search title copy the call's title, so a late title reaches them.
        if is_title {
            return end::queue_first_job(connection, ended, arrival.version).await;
        }
        return match class {
            LineClass::Speech => end::queue_first_job(connection, ended, arrival.version).await,
            // No content: a new revision would only rerun the transcript step on the same text.
            LineClass::SessionStart | LineClass::Resume | LineClass::Signal => Ok(()),
        };
    }
    // Says nothing about the meeting going on, so it never reopens a call.
    if class == LineClass::Signal {
        return add_line(connection, arrival, ended, UseInNote::No).await;
    }
    // The tab keeps capturing until it hears about a Stop, and a deliberate end is final, so lines
    // said after one are not part of the call. Only a resume, or a new session, starts a new call.
    let is_content_line = matches!(class, LineClass::Speech | LineClass::SessionStart);
    if is_content_line && reason.end_kind() == EndKind::Deliberate {
        return add_line(connection, arrival, ended, UseInNote::No).await;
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
        arrival.limits,
    )
    .await?;
    if let Ok(reopened) = rejoined {
        return step_line(connection, arrival, ended, reopened).await;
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

async fn add_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    use_in_note: UseInNote,
) -> Result<()> {
    sessions::add_line(
        connection,
        call_row.call_id(),
        arrival.observation,
        arrival.new.source_kind,
        &arrival.new.stream_key,
        &arrival.intake.line,
        use_in_note,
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
        // An open call is alive: its sessions' heartbeats reach the server through a pause, and
        // the idle sweep ends one whose sessions died.
        match current {
            Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => {
                return Ok((latest, current));
            }
            Call::Ended { .. } => {}
        }
        let rejoin = CallEvent::Rejoined { at: intake.at };
        let rejoined = row::apply(
            connection,
            &latest,
            &current,
            &rejoin,
            Some(arrival.observation),
            arrival.version,
            arrival.limits,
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
        // The title is written with the line; to the lifecycle it shows the call is live, like a
        // roster line.
        CallLine::Titled { .. } => CallEvent::Heard {
            signal: CallSignal::Roster,
            at,
        },
        CallLine::PauseRequested => CallEvent::PauseRequested { at },
        CallLine::ResumeRequested => CallEvent::ResumeRequested { at },
        CallLine::SourceEnded(reason) => {
            if is_held_by_other_session(connection, arrival, call_row).await? {
                return Ok(Vec::new());
            }
            CallEvent::SourceEnded {
                reason: *reason,
                at,
            }
        }
        // A popup Stop ends the call only when no other tab holds it, like a tab's own end.
        CallLine::UserStopped => {
            if is_held_by_other_session(connection, arrival, call_row).await? {
                return Ok(Vec::new());
            }
            CallEvent::UserStopped { at }
        }
        CallLine::Unrecognised => return Ok(Vec::new()),
    };
    Ok(vec![event])
}

async fn is_held_by_other_session(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
) -> Result<bool> {
    let new = arrival.new;
    sessions::has_other_live_session(
        connection,
        call_row.call_id(),
        new.source_kind,
        &new.stream_key,
        arrival.limits.idle_timeout(),
    )
    .await
}
