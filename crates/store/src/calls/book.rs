//! Which call a new line belongs to, and which events it sends there.
//!
//! - A linked session's line goes to its call while the call is open.
//! - A linked session's line on an ended call is a late line. Core's `LineClass` decides what
//!   it may do: only speech, a session start or a resume reopens an ended call.
//!   - Said before a source end or a Stop, it joins that call's input. Only speech queues a new
//!     revision. An idle end has no "before": a backlog upload carries old times by nature.
//!   - An `End` line (a source end, a Stop) settles a drop end to its more precise reason, by
//!     capture time (core's `step`); otherwise it joins the record only.
//!   - An `Alive` line (heartbeat, health) rejoins a call that ended in a drop: an `idle` end at
//!     any time, since the server guessed it while lines waited elsewhere; a `page_unload` end only
//!     when said after it.
//!   - A `Signal` line (pause, unknown) joins the call's record only, after any end reason.
//!   - After a deliberate end (decision 55), a session that ended (its own end, or the tray's
//!     Stop) opens a new call only with a resume; its speech joins the ended call's record, since
//!     the tab had not yet heard about the end. A session with no end opens a new call.
//!   - After a user Stop, a content line said after the Stop that joins the record keeps its
//!     arrival and loses its body (`withheld.rs`, decision 104). Life lines keep their bytes.
//!   - After a drop, the line rejoins the call when `step` allows it (within the rejoin window), or
//!     opens a new call and moves the session there. So no stored speech is left outside a call.
//! - An unlinked session's first line joins or opens a call by `join.rs`.
//! - Every session end is stored with its capture time. A session's end ends its call only when
//!   no other session holds it at that time (`sessions::has_other_live_session`), and then with
//!   the newest stored session end: two tabs on one meeting share a call, and a tab that died
//!   unseen does not turn the last tab's `left` into a drop. Every end path first splits off the
//!   next meeting with the same key (`split.rs`), which joined while an outage held an end back.
//!   An idle end settles to the newest stored session end when no session without an end spoke
//!   after it.

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallLimits, CallLine, CallSession, CallSignal, EndKind,
    LineClass, LineContent, ObservationId, PipelineVersion,
};
use sqlx::PgConnection;

use super::row::{self, CallRow};
use super::sessions::UseInNote;
use super::withheld::{self, LineBody};
use super::{CallIntake, RefusedSettle, end, join, sessions, settle};
use crate::{Error, NewObservation, Result};

/// One stored line on its way to a call.
pub(super) struct Arrival<'line> {
    pub new: &'line NewObservation,
    pub intake: &'line CallIntake,
    pub observation: ObservationId,
    /// The body the line was stored with.
    pub body: LineBody,
    pub version: &'line PipelineVersion,
    pub limits: CallLimits,
}

/// Routes the stored line to its call. A settle `step` refused comes back for the log.
pub(super) async fn route(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
) -> Result<Option<RefusedSettle>> {
    let new = arrival.new;
    let linked = row::linked(connection, new.source_kind, &new.stream_key).await?;
    let Some(linked) = linked else {
        let (joined, current, refused) = join::join_or_open(connection, arrival).await?;
        row::link_session(
            connection,
            new.source_kind,
            &new.stream_key,
            joined.call_id(),
        )
        .await?;
        step_line(connection, arrival, &joined, current).await?;
        return Ok(refused);
    };
    match linked.call()? {
        Call::Ended { reason, ended_at } => {
            late_line(connection, arrival, &linked, reason, ended_at).await
        }
        open @ (Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. }) => {
            step_line(connection, arrival, &linked, open).await?;
            Ok(None)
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
    for event in events_for(connection, arrival, call_row, &current).await? {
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
    match arrival.intake.line {
        CallLine::UserStopped => {
            let source = arrival.new.source_kind;
            sessions::stop_sessions_after_user_stop(
                connection,
                call_row.call_id(),
                source,
                &current,
            )
            .await
        }
        CallLine::Opened { .. }
        | CallLine::Heard(_)
        | CallLine::PauseRequested
        | CallLine::ResumeRequested
        | CallLine::SourceEnded(_)
        | CallLine::Titled { .. }
        | CallLine::Unrecognised => Ok(()),
    }
}

async fn late_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<Option<RefusedSettle>> {
    let intake = arrival.intake;
    let class = intake.line.class();
    // Said before the tab left or the user stopped, uploaded after: the call's note needs it.
    // An idle end has no such edge, since a backlog upload carries old times by nature.
    let use_in_note = if intake.at <= ended_at && reason != CallEndReason::Idle {
        UseInNote::Yes
    } else {
        UseInNote::No
    };
    let current = Call::Ended { reason, ended_at };
    match (class, use_in_note) {
        (LineClass::End, UseInNote::Yes | UseInNote::No) => {
            add_line(connection, arrival, ended, use_in_note).await?;
            settle::settle_end(connection, arrival, ended, current).await
        }
        (LineClass::Signal, UseInNote::Yes) => {
            add_line(connection, arrival, ended, use_in_note).await?;
            Ok(None)
        }
        (LineClass::Signal, UseInNote::No) => {
            add_to_record(connection, arrival, ended, reason).await?;
            Ok(None)
        }
        (
            LineClass::Speech | LineClass::SessionStart | LineClass::Resume | LineClass::Alive,
            UseInNote::Yes,
        ) => {
            said_before_end(connection, arrival, ended).await?;
            Ok(None)
        }
        (
            LineClass::Speech | LineClass::SessionStart | LineClass::Resume | LineClass::Alive,
            UseInNote::No,
        ) => {
            said_after_end(connection, arrival, ended, reason, ended_at).await?;
            Ok(None)
        }
    }
}

/// A line said after the call ended, that may show the meeting goes on: it rejoins the call,
/// opens a new one, or joins the record only.
async fn said_after_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let intake = arrival.intake;
    let class = intake.line.class();
    let current = Call::Ended { reason, ended_at };
    let is_content_line = matches!(
        class,
        LineClass::Speech | LineClass::SessionStart | LineClass::Alive
    );
    if is_content_line && reason.end_kind() == EndKind::Deliberate {
        return after_deliberate_end(connection, arrival, ended, reason).await;
    }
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
        end_silent_siblings(connection, arrival, ended, reason, ended_at).await?;
        return step_line(connection, arrival, ended, reopened).await;
    }
    // A session's heartbeat past the rejoin window says nothing new; only speech, a start or a
    // resume opens a new call.
    if class == LineClass::Alive {
        return add_line(connection, arrival, ended, UseInNote::No).await;
    }
    open_after(connection, arrival, ended).await
}

/// A line said after a deliberate end, that shows the meeting goes on. A deliberate end is final
/// (decision 55). The tab keeps capturing until it hears about a Stop or its own Leave, so a
/// session that ended joins the line to the call's record only. A session that never ended, such
/// as a tab in Meet's reconnect overlay that the sibling rule judged dead, is still in the
/// meeting: its line opens a new call, so its speech reaches a note.
async fn after_deliberate_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
) -> Result<()> {
    let (new, intake) = (arrival.new, arrival.intake);
    let session = sessions::session(connection, new.source_kind, &new.stream_key).await?;
    match session.after_line(&intake.line, intake.at) {
        CallSession::Attached => open_after(connection, arrival, ended).await,
        CallSession::Ended { .. } => add_to_record(connection, arrival, ended, reason).await,
    }
}

/// Adds a line said after `ended` ended to the call's record only. After a user Stop the source
/// keeps capturing until it hears of the Stop, so a content line was stored with no body
/// (`withheld.rs`, decision 104): nothing the user said after the Stop is stored.
async fn add_to_record(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
    reason: CallEndReason,
) -> Result<()> {
    let is_user_stop = reason == CallEndReason::UserStopped;
    match (arrival.intake.line.content(), arrival.body) {
        // Recorded with no title: a title said after the Stop names nothing.
        (LineContent::Content, LineBody::Withheld) if is_user_stop => {
            record_line(connection, arrival, ended, UseInNote::No).await
        }
        // The withheld rule and this route disagree: storing the offered body would keep what
        // was said after the Stop.
        (LineContent::Content, LineBody::Offered) if is_user_stop => Err(Error::Corrupt {
            field: "withheld line body",
        }),
        (LineContent::Content | LineContent::LifeOnly, LineBody::Offered | LineBody::Withheld) => {
            add_line(connection, arrival, ended, UseInNote::No).await
        }
    }
}

/// A late line said before the call's end joins its input; speech opens the next revision.
async fn said_before_end(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
) -> Result<()> {
    add_line(connection, arrival, ended, UseInNote::Yes).await?;
    match arrival.intake.line.class() {
        LineClass::Speech => end::queue_first_job(connection, ended, arrival.version).await,
        // No content: a new revision would only rerun the transcript step on the same text.
        LineClass::SessionStart
        | LineClass::Resume
        | LineClass::Alive
        | LineClass::End
        | LineClass::Signal => Ok(()),
    }
}

/// A line that goes on after `ended` and may not rejoin it: a new call with the same key, and
/// the session moves there.
async fn open_after(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    ended: &CallRow,
) -> Result<()> {
    let new = arrival.new;
    let opened = row::insert(
        connection,
        new.source_kind,
        &ended.meeting_key,
        ended.title.as_deref(),
        arrival.intake.at,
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

/// Adds the line to `call_row`. A title line names the call when it has no title yet.
async fn add_line(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    use_in_note: UseInNote,
) -> Result<()> {
    withheld::offered_only(arrival.body)?;
    record_line(connection, arrival, call_row, use_in_note).await?;
    match &arrival.intake.line {
        CallLine::Titled { title } => {
            end::title_untitled(connection, call_row.call_id(), title).await
        }
        CallLine::Opened { .. }
        | CallLine::Heard(_)
        | CallLine::PauseRequested
        | CallLine::ResumeRequested
        | CallLine::SourceEnded(_)
        | CallLine::UserStopped
        | CallLine::Unrecognised => Ok(()),
    }
}

async fn record_line(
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
        arrival.intake,
        use_in_note,
    )
    .await?;
    Ok(())
}

/// The events one line sends to its open call. A session's end sends none while another
/// session still holds the call.
async fn events_for(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    current: &Call,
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
        // A popup Stop ends the call only when no other tab holds it, like a tab's own end.
        CallLine::SourceEnded(_) | CallLine::UserStopped => {
            let ended = settle::end_open_call(connection, arrival, call_row, current).await?;
            return Ok(ended.into_iter().collect());
        }
        CallLine::Titled { .. } | CallLine::Unrecognised => return Ok(Vec::new()),
    };
    Ok(vec![event])
}

/// A rejoin after a drop: the sessions silent through the drop are dead, so they hold the call
/// no longer, and the rejoining session's end can end it.
pub(super) async fn end_silent_siblings(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    call_row: &CallRow,
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let rejoining = (arrival.new.source_kind, arrival.new.stream_key.as_str());
    sessions::end_silent_siblings(connection, call_row.call_id(), rejoining, reason, ended_at).await
}
