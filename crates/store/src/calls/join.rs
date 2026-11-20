//! Which call an unlinked session's first line joins.
//!
//! - An `Opened` line joins the newest call with its meeting key while that call is open and
//!   heard within the idle limit of the start, such as a second tab on a meeting, paused or not.
//!   A call silent for longer ends `idle` at its last line first. Otherwise it rejoins a call
//!   that ended in a drop, within the rejoin window, and opens a new call when `step` refuses
//!   the rejoin.
//! - A session whose first stored line is not `Opened` opens a call keyed by the session itself,
//!   since the line carries no meeting key. It stays that titleless call: the outbox uploads a
//!   session's lines in order, so this happens only when the `Opened` line never reached the
//!   server.

use lifefs_core::{Call, CallEvent, CallLine};
use sqlx::PgConnection;

use super::book::{Arrival, end_silent_siblings};
use super::row::{self, CallRow};
use crate::Result;

/// The call the session's first line joins, and its state.
pub(super) async fn join_or_open(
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
        // A call silent for the idle limit before this start lost its sessions unseen (the Mac
        // shut down mid call); core ends it at its last line, and the start may rejoin it below.
        let current = match current {
            Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => {
                let silence = CallEvent::SessionStartedAfterSilence { at: intake.at };
                let stale = row::apply(
                    connection,
                    &latest,
                    &current,
                    &silence,
                    Some(arrival.observation),
                    arrival.version,
                    arrival.limits,
                )
                .await?;
                match stale {
                    Ok(ended) => ended,
                    Err(_heard_lately) => return Ok((latest, current)),
                }
            }
            ended @ Call::Ended { .. } => ended,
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
            return Ok((latest, reopened));
        }
    }
    opened(row::insert(connection, source, meeting_key, title.as_deref(), intake.at).await?)
}

fn opened(row: CallRow) -> Result<(CallRow, Call)> {
    let current = row.call()?;
    Ok((row, current))
}
