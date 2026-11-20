//! The pause switch log (decision 54). The desktop appends a row each time the user pauses or
//! resumes a source; the native host reads the log to refuse Meet content captured while Meet
//! was paused, and tells each tab to pause. The log keeps when each switch happened, not only the
//! current state, so a line that reaches a gate late is judged by when it was captured.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;
use rusqlite::{OptionalExtension as _, params};

use crate::entry::InvalidTransition;
use crate::{Outbox, OutboxError};

// The longest a captured line can wait upstream (a tab queue, the worker's unacked store, the
// outbox itself) is far below this, so a line older than the kept log is never judged.
const KEPT_LOG: SignedDuration = SignedDuration::from_hours(30 * 24);

/// What a switch turned the source to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchedTo {
    Paused,
    Recording,
}

impl SwitchedTo {
    const fn name(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::Recording => "recording",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "paused" => Some(Self::Paused),
            "recording" => Some(Self::Recording),
            _ => None,
        }
    }
}

/// Whether the server has the switch yet. A pause applies here first and is told to the server
/// after, so an outage still pauses capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSync {
    Owed,
    Told,
    /// A later resume made it moot before the server heard it. The local log still holds the
    /// pause, so a late line from that span is refused here.
    Superseded,
}

impl ServerSync {
    const fn name(self) -> &'static str {
        match self {
            Self::Owed => "owed",
            Self::Told => "told",
            Self::Superseded => "superseded",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "owed" => Some(Self::Owed),
            "told" => Some(Self::Told),
            "superseded" => Some(Self::Superseded),
            _ => None,
        }
    }

    /// The next sync state. Only an owed switch moves; `Told` and `Superseded` are final.
    ///
    /// # Errors
    ///
    /// Returns `InvalidTransition` for an event the state does not accept.
    pub(crate) const fn step(self, event: SyncEvent) -> Result<Self, InvalidTransition> {
        match (self, event) {
            (Self::Owed, SyncEvent::ServerHeard) => Ok(Self::Told),
            (Self::Owed, SyncEvent::ResumedFirst) => Ok(Self::Superseded),
            (Self::Told | Self::Superseded, SyncEvent::ServerHeard | SyncEvent::ResumedFirst) => {
                Err(InvalidTransition {
                    state: self.name(),
                    event: event.name(),
                })
            }
        }
    }
}

/// What happens to a switch the server has not heard yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyncEvent {
    /// The server stored the switch.
    ServerHeard,
    /// The user resumed the source before the server heard its pause.
    ResumedFirst,
}

impl SyncEvent {
    const fn name(self) -> &'static str {
        match self {
            Self::ServerHeard => "server_heard",
            Self::ResumedFirst => "resumed_first",
        }
    }
}

/// One stored switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceSwitch {
    pub id: i64,
    pub source: SourceKind,
    pub switched_to: SwitchedTo,
    pub at: Timestamp,
    pub server_sync: ServerSync,
}

/// The kept switches, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwitchLog(Vec<SourceSwitch>);

impl SwitchLog {
    /// Whether `source` was paused at `at`: the newest switch at or before `at` paused it.
    #[must_use]
    pub fn is_paused_at(&self, source: SourceKind, at: Timestamp) -> bool {
        self.newest(source, |switch| switch.at <= at)
            .is_some_and(|switch| switch.switched_to == SwitchedTo::Paused)
    }

    /// Whether `source` is paused now: its newest switch paused it. For a line with no capture
    /// time.
    #[must_use]
    pub fn is_paused(&self, source: SourceKind) -> bool {
        self.newest(source, |_| true)
            .is_some_and(|switch| switch.switched_to == SwitchedTo::Paused)
    }

    /// The newest switch of `source`, if it has one.
    #[must_use]
    pub fn latest(&self, source: SourceKind) -> Option<&SourceSwitch> {
        self.newest(source, |_| true)
    }

    /// Switches the server has not been told yet, oldest first.
    pub fn owed(&self) -> impl Iterator<Item = &SourceSwitch> {
        self.0
            .iter()
            .filter(|switch| switch.server_sync == ServerSync::Owed)
    }

    fn newest(
        &self,
        source: SourceKind,
        counts: impl Fn(&SourceSwitch) -> bool,
    ) -> Option<&SourceSwitch> {
        self.0
            .iter()
            .filter(|switch| switch.source == source && counts(switch))
            .max_by_key(|switch| (switch.at, switch.id))
    }
}

impl Outbox {
    /// Appends a switch and drops switches older than the kept log, except each source's
    /// newest. A resume supersedes the source's owed pauses: telling the server a pause after
    /// its resume would pause it again. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn record_switch(
        &self,
        source: SourceKind,
        switched_to: SwitchedTo,
        at: Timestamp,
        server_sync: ServerSync,
    ) -> Result<(), OutboxError> {
        let name: &'static str = source.into();
        let oldest_kept_ms = Timestamp::now()
            .checked_sub(KEPT_LOG)
            .map_or(0, Timestamp::as_millisecond);
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO source_switches (source, switched_to, at_ms, server_sync)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    name,
                    switched_to.name(),
                    at.as_millisecond(),
                    server_sync.name()
                ],
            )?;
            if switched_to == SwitchedTo::Recording {
                let owed_ids = transaction
                    .prepare(
                        "SELECT id FROM source_switches WHERE source = ?1 AND server_sync = 'owed'",
                    )?
                    .query_map(params![name], |row| row.get::<_, i64>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                for id in owed_ids {
                    step_sync(transaction, id, SyncEvent::ResumedFirst)?;
                }
            }
            transaction.execute(
                "DELETE FROM source_switches AS old WHERE old.at_ms < ?1 AND EXISTS (
                     SELECT 1 FROM source_switches AS newer
                     WHERE newer.source = old.source
                       AND (newer.at_ms, newer.id) > (old.at_ms, old.id))",
                params![oldest_kept_ms],
            )?;
            Ok(())
        })
    }

    /// Records that the server has switch `id`.
    ///
    /// # Errors
    ///
    /// Returns the database error, `CorruptSwitch` for an unknown id or an unreadable state, or
    /// `InvalidTransition` for a switch that is not owed.
    pub fn mark_switch_told(&self, id: i64) -> Result<(), OutboxError> {
        self.write(|transaction| step_sync(transaction, id, SyncEvent::ServerHeard))
    }

    /// The kept switch log.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptSwitch` for a row this build cannot read.
    pub fn switch_log(&self) -> Result<SwitchLog, OutboxError> {
        self.write(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT id, source, switched_to, at_ms, server_sync FROM source_switches
                 ORDER BY id",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|(id, source, switched_to, at_ms, server_sync)| {
                    let corrupt = |field| OutboxError::CorruptSwitch { id, field };
                    Ok(SourceSwitch {
                        id,
                        source: source.parse().map_err(|_| corrupt("source"))?,
                        switched_to: SwitchedTo::parse(&switched_to)
                            .ok_or_else(|| corrupt("switched_to"))?,
                        at: Timestamp::from_millisecond(at_ms).map_err(|_| corrupt("at_ms"))?,
                        server_sync: ServerSync::parse(&server_sync)
                            .ok_or_else(|| corrupt("server_sync"))?,
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(SwitchLog)
        })
    }
}

/// Reads switch `id`'s sync state, steps it and writes the result, inside the caller's
/// transaction.
fn step_sync(
    transaction: &rusqlite::Transaction<'_>,
    id: i64,
    event: SyncEvent,
) -> Result<(), OutboxError> {
    let corrupt = |field| OutboxError::CorruptSwitch { id, field };
    let stored: String = transaction
        .query_row(
            "SELECT server_sync FROM source_switches WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| corrupt("id"))?;
    let next = ServerSync::parse(&stored)
        .ok_or_else(|| corrupt("server_sync"))?
        .step(event)?;
    transaction.execute(
        "UPDATE source_switches SET server_sync = ?2 WHERE id = ?1",
        params![id, next.name()],
    )?;
    Ok(())
}
