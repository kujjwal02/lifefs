//! The pause of each device source on this Mac (decision 72), and the Meet sessions it declined.
//! The desktop writes a pause or a resume; the native host, another process, reads it once per
//! Meet session at `call_started`. A declined session is stored, so a replay or a later event of it
//! is refused whatever the pause says by then.
//!
//! A pause is stored as spans, one row each, with the open span's `resumed_at_ms` empty. Every
//! closed span a call start could still fall in is kept, so a start that waited in a tab across a
//! host outage and two pauses is judged by its own span.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{PauseSpan, SourceKind, SourcePause, SourcePauseEvent};
use rusqlite::{OptionalExtension as _, params};

use crate::{Outbox, OutboxError};

// A tab keeps an unsent `call_started` in memory for as long as it stays open, which the Mac
// cannot see. A Meet session lasts hours and a tab open for a week is not a call, so a start older
// than this is never judged: its span and its decline are dropped.
const JUDGED_STARTS_SPAN: SignedDuration = SignedDuration::from_hours(7 * 24);

fn oldest_judged_ms(now: Timestamp) -> i64 {
    now.checked_sub(JUDGED_STARTS_SPAN)
        .map_or(0, Timestamp::as_millisecond)
}

impl Outbox {
    /// The pause of `source` now.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptPause` for a row this build cannot read.
    pub fn source_pause(&self, source: SourceKind) -> Result<SourcePause, OutboxError> {
        self.read(|transaction| read_pause(transaction, source))
    }

    /// Applies the user's pause or resume of `source` and returns the new state. Drops closed
    /// spans no judged start can fall in. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error, `CorruptPause`, or `InvalidPause` for a pause of a paused
    /// source or a resume of one that is not paused.
    pub fn step_source_pause(
        &self,
        source: SourceKind,
        event: SourcePauseEvent,
    ) -> Result<SourcePause, OutboxError> {
        let name: &'static str = source.into();
        let oldest_kept_ms = oldest_judged_ms(Timestamp::now());
        self.write(|transaction| {
            read_pause(transaction, source)?.step(event)?;
            match event {
                SourcePauseEvent::Pause { at } => transaction.execute(
                    "INSERT INTO source_pause_spans (source, paused_at_ms) VALUES (?1, ?2)",
                    params![name, at.as_millisecond()],
                )?,
                SourcePauseEvent::Resume { at } => transaction.execute(
                    "UPDATE source_pause_spans SET resumed_at_ms = ?2
                     WHERE source = ?1 AND resumed_at_ms IS NULL",
                    params![name, at.as_millisecond()],
                )?,
            };
            transaction.execute(
                "DELETE FROM source_pause_spans WHERE source = ?1 AND resumed_at_ms < ?2",
                params![name, oldest_kept_ms],
            )?;
            read_pause(transaction, source)
        })
    }

    /// Records that the Meet session `session_id`, which started at `started_at`, is not
    /// recorded. Drops declines past the kept span. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn decline_session(
        &self,
        session_id: &str,
        started_at: Timestamp,
    ) -> Result<(), OutboxError> {
        let now = Timestamp::now();
        let oldest_kept_ms = oldest_judged_ms(now);
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO declined_sessions (session_id, started_at_ms, declined_at_ms)
                 VALUES (?1, ?2, ?3) ON CONFLICT (session_id) DO NOTHING",
                params![
                    session_id,
                    started_at.as_millisecond(),
                    now.as_millisecond()
                ],
            )?;
            transaction.execute(
                "DELETE FROM declined_sessions WHERE declined_at_ms < ?1",
                params![oldest_kept_ms],
            )?;
            Ok(())
        })
    }

    /// Whether the Meet session `session_id` was declined at its start.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn is_session_declined(&self, session_id: &str) -> Result<bool, OutboxError> {
        self.read(|transaction| {
            Ok(transaction
                .query_row(
                    "SELECT 1 FROM declined_sessions WHERE session_id = ?1",
                    params![session_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }
}

/// The stored spans of `source` as one state. Only the newest span may be open.
fn read_pause(
    transaction: &rusqlite::Transaction<'_>,
    source: SourceKind,
) -> Result<SourcePause, OutboxError> {
    let name: &'static str = source.into();
    let corrupt = |field| OutboxError::CorruptPause {
        source_kind: name,
        field,
    };
    let mut statement = transaction.prepare_cached(
        "SELECT paused_at_ms, resumed_at_ms FROM source_pause_spans
         WHERE source = ?1 ORDER BY paused_at_ms",
    )?;
    let rows = statement
        .query_map(params![name], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut pause = SourcePause::NEVER_PAUSED;
    for (paused_at_ms, resumed_at_ms) in rows {
        let paused_at =
            Timestamp::from_millisecond(paused_at_ms).map_err(|_| corrupt("paused_at_ms"))?;
        pause = match (pause, resumed_at_ms) {
            (SourcePause::Recording { mut earlier }, Some(resumed_at_ms)) => {
                earlier.push(PauseSpan {
                    paused_at,
                    resumed_at: Timestamp::from_millisecond(resumed_at_ms)
                        .map_err(|_| corrupt("resumed_at_ms"))?,
                });
                SourcePause::Recording { earlier }
            }
            (SourcePause::Recording { earlier }, None) => SourcePause::Paused {
                since: paused_at,
                earlier,
            },
            // An open span that is not the newest.
            (SourcePause::Paused { .. }, _) => return Err(corrupt("resumed_at_ms")),
        };
    }
    Ok(pause)
}
