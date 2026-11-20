//! The pause of each device source on this Mac (decision 72), and the Meet sessions it declined.
//! The desktop writes a pause or a resume; the native host, another process, reads it once per
//! Meet session at `call_started`. A declined session is stored, so a replay or a later event of it
//! is refused whatever the pause says by then.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{SourceKind, SourcePause, SourcePauseEvent};
use rusqlite::{OptionalExtension as _, params};

use crate::{Outbox, OutboxError};

// A Meet session lasts hours and the worker drops a session's unsent events after a day, so a
// decline older than this is never asked about.
const KEPT_DECLINES: SignedDuration = SignedDuration::from_hours(7 * 24);

impl Outbox {
    /// The pause of `source` now.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptPause` for a row this build cannot read.
    pub fn source_pause(&self, source: SourceKind) -> Result<SourcePause, OutboxError> {
        self.read(|transaction| read_pause(transaction, source))
    }

    /// Applies the user's pause or resume of `source` and returns the new state. Commits before
    /// it returns.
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
        self.write(|transaction| {
            let next = read_pause(transaction, source)?.step(event)?;
            let (paused_at, resumed_at) = match next {
                SourcePause::Paused { since } => (since, None),
                SourcePause::Resumed {
                    paused_at,
                    resumed_at,
                } => (paused_at, Some(resumed_at)),
                SourcePause::NeverPaused => return Ok(next),
            };
            transaction.execute(
                "INSERT INTO source_pauses (source, state, paused_at_ms, resumed_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (source) DO UPDATE SET state = ?2, paused_at_ms = ?3,
                     resumed_at_ms = ?4",
                params![
                    name,
                    next.name(),
                    paused_at.as_millisecond(),
                    resumed_at.map(Timestamp::as_millisecond)
                ],
            )?;
            Ok(next)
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
        let oldest_kept_ms = now
            .checked_sub(KEPT_DECLINES)
            .map_or(0, Timestamp::as_millisecond);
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

fn read_pause(
    transaction: &rusqlite::Transaction<'_>,
    source: SourceKind,
) -> Result<SourcePause, OutboxError> {
    let name: &'static str = source.into();
    let corrupt = |field| OutboxError::CorruptPause {
        source_kind: name,
        field,
    };
    let row = transaction
        .query_row(
            "SELECT state, paused_at_ms, resumed_at_ms FROM source_pauses WHERE source = ?1",
            params![name],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((state, paused_at_ms, resumed_at_ms)) = row else {
        return Ok(SourcePause::NeverPaused);
    };
    let paused_at =
        Timestamp::from_millisecond(paused_at_ms).map_err(|_| corrupt("paused_at_ms"))?;
    match (state.as_str(), resumed_at_ms) {
        ("paused", None) => Ok(SourcePause::Paused { since: paused_at }),
        ("resumed", Some(resumed_at_ms)) => Ok(SourcePause::Resumed {
            paused_at,
            resumed_at: Timestamp::from_millisecond(resumed_at_ms)
                .map_err(|_| corrupt("resumed_at_ms"))?,
        }),
        _ => Err(corrupt("state")),
    }
}
