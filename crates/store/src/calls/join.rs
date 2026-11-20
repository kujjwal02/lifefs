//! Which call an unlinked session's first line joins.
//!
//! - An `Opened` line joins the newest call with its meeting key while that call is open and
//!   heard within the idle limit of the start, such as a second tab on a meeting, paused or not.
//!   The newest call first splits off a next meeting, which then is the newest. A call silent
//!   for longer ends `idle` at its last line first, and settles as the sweep's idle end does.
//!   Otherwise it rejoins a call that ended in a drop, within the rejoin window, and opens a new
//!   call when `step` refuses the rejoin.
//! - Known limit: a late `Opened` of the earlier meeting, uploaded after a split, joins the next
//!   meeting's call, and a start said before a deliberate end but uploaded after it opens a new
//!   call.
//! - A session whose first stored line is not `Opened` opens a call keyed by the session itself,
//!   since the line carries no meeting key. It stays that titleless call: the outbox uploads a
//!   session's lines in order, so this happens only when the `Opened` line never reached the
//!   server.

use lifefs_core::{Call, CallEvent, CallLine};
use sqlx::PgConnection;

use super::RefusedSettle;
use super::book::{Arrival, end_silent_siblings};
use super::row::{self, CallRow};
use super::settle::{self, IdleSettle};
use super::split;
use crate::Result;

/// The call the session's first line joins, its state, and an idle settle `step` refused on the
/// way, for the log.
pub(super) async fn join_or_open(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
) -> Result<(CallRow, Call, Option<RefusedSettle>)> {
    let (new, intake) = (arrival.new, arrival.intake);
    let CallLine::Opened { meeting_key, title } = &intake.line else {
        let row = row::insert(
            connection,
            new.source_kind,
            &new.stream_key,
            None,
            intake.at,
        )
        .await?;
        let current = row.call()?;
        return Ok((row, current, None));
    };
    let source = new.source_kind;
    let mut refused = None;
    if let Some(latest) = row::latest_for_key(connection, source, meeting_key).await? {
        split::split_next_meeting(
            connection,
            &latest,
            latest.call()?,
            arrival.version,
            arrival.limits,
        )
        .await?;
    }
    // A split makes the next meeting's call the newest with the key: the start belongs there.
    if let Some(latest) = row::latest_for_key(connection, source, meeting_key).await? {
        let current = match end_if_silent(connection, arrival, &latest).await? {
            Silence::HeardLately(open) => return Ok((latest, open, None)),
            Silence::Ended(settled) => {
                refused = settled.refused;
                settled.call
            }
        };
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
        if let (Ok(reopened), Call::Ended { reason, ended_at }) = (rejoined, current) {
            end_silent_siblings(connection, arrival, &latest, reason, ended_at).await?;
            return Ok((latest, reopened, refused));
        }
    }
    let row = row::insert(connection, source, meeting_key, title.as_deref(), intake.at).await?;
    let current = row.call()?;
    Ok((row, current, refused))
}

/// Where the newest call with the start's key stands.
enum Silence {
    /// Open and heard within the idle limit: the start joins it.
    HeardLately(Call),
    /// Ended, before this start or by it, and settled.
    Ended(IdleSettle),
}

/// An open call is alive: its sessions' heartbeats reach the server through a pause, and the idle
/// sweep ends one whose sessions died. A call silent for the idle limit before this start lost
/// its sessions unseen (the Mac shut down mid call): core ends it at its last line, and it
/// settles as the sweep's idle end does.
async fn end_if_silent(
    connection: &mut PgConnection,
    arrival: &Arrival<'_>,
    latest: &CallRow,
) -> Result<Silence> {
    let current = latest.call()?;
    match current {
        Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => {}
        ended @ Call::Ended { .. } => {
            return Ok(Silence::Ended(IdleSettle {
                call: ended,
                refused: None,
            }));
        }
    }
    let silence = CallEvent::SessionStartedAfterSilence {
        at: arrival.intake.at,
    };
    let stale = row::apply(
        connection,
        latest,
        &current,
        &silence,
        Some(arrival.observation),
        arrival.version,
        arrival.limits,
    )
    .await?;
    let Ok(ended) = stale else {
        return Ok(Silence::HeardLately(current));
    };
    let settled =
        settle::settle_idle_end(connection, latest, ended, arrival.version, arrival.limits).await?;
    Ok(Silence::Ended(settled))
}
