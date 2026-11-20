//! Migrations, tracked in `PRAGMA user_version`. One step per entry. `rusqlite_migration` is not a
//! workspace dependency and four tables do not justify adding it.

use rusqlite::Connection;

use crate::OutboxError;

const MIGRATIONS: [&str; 7] = [
    "
CREATE TABLE outbox (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    source        TEXT NOT NULL,
    external_id   TEXT NOT NULL,
    stream_key    TEXT NOT NULL,
    observed_at   TEXT NOT NULL,
    body          TEXT NOT NULL,
    state         TEXT NOT NULL CHECK (state IN ('pending', 'sending', 'sent', 'rejected')),
    reject_reason TEXT,
    attempts      INTEGER NOT NULL DEFAULT 0,
    enqueued_at   TEXT NOT NULL,
    UNIQUE (source, external_id),
    CHECK ((state = 'rejected') = (reject_reason IS NOT NULL))
);
CREATE INDEX outbox_by_state ON outbox (state, id);
",
    "
CREATE TABLE stop_requests (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id   TEXT NOT NULL,
    requested_at TEXT NOT NULL
);
",
    // `attempts` counted claims. A row now counts only the uploads that failed, and waits until
    // `due_at_ms` (Unix milliseconds) before the drainer takes it again.
    "
ALTER TABLE outbox RENAME COLUMN attempts TO failed_attempts;
UPDATE outbox SET failed_attempts = 0;
ALTER TABLE outbox ADD COLUMN due_at_ms INTEGER NOT NULL DEFAULT 0;
",
    "
CREATE TABLE paused_sources (
    source    TEXT PRIMARY KEY,
    paused_at TEXT NOT NULL
);
",
    // The current paused list became a switch log, so a gate can ask whether a source was paused
    // when a line was captured. A source paused before keeps its pause, as told to the server.
    "
CREATE TABLE source_switches (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    source      TEXT NOT NULL,
    switched_to TEXT NOT NULL CHECK (switched_to IN ('paused', 'recording')),
    at_ms       INTEGER NOT NULL,
    server_sync TEXT NOT NULL CHECK (server_sync IN ('owed', 'told', 'superseded'))
);
CREATE INDEX source_switches_by_source ON source_switches (source, at_ms, id);
INSERT INTO source_switches (source, switched_to, at_ms, server_sync)
    SELECT source, 'paused',
        CAST(COALESCE(unixepoch(paused_at, 'subsec'), unixepoch('now', 'subsec')) * 1000 AS INTEGER),
        'told'
    FROM paused_sources;
DROP TABLE paused_sources;
",
    // A stream's rows are read by `(source, stream_key)`: a huddle resume and the first Meet read.
    // `prune_sent` drops sent rows by state and age.
    "
CREATE INDEX outbox_by_stream ON outbox (source, stream_key, id);
CREATE INDEX outbox_by_state_age ON outbox (state, enqueued_at);
",
    // A pause stops new calls only (decision 72), so one state per device source replaces the
    // switch log. A resume keeps the pause before it, so a call start that arrives late is still
    // judged by the pause it fell in. A declined Meet session stays declined for its life. A Meet
    // call an earlier build stored while paused, and still open at the upgrade, is declined here,
    // since that build stored its start with no judgement.
    "
CREATE TABLE source_pauses (
    source        TEXT PRIMARY KEY,
    state         TEXT NOT NULL CHECK (state IN ('paused', 'resumed')),
    paused_at_ms  INTEGER NOT NULL,
    resumed_at_ms INTEGER,
    CHECK ((state = 'resumed') = (resumed_at_ms IS NOT NULL))
);
INSERT INTO source_pauses (source, state, paused_at_ms, resumed_at_ms)
SELECT source, state, paused_at_ms, resumed_at_ms FROM (
    SELECT newest.source,
        CASE newest.switched_to WHEN 'paused' THEN 'paused' ELSE 'resumed' END AS state,
        CASE newest.switched_to WHEN 'paused' THEN newest.at_ms ELSE (
            SELECT MAX(pause.at_ms) FROM source_switches AS pause
            WHERE pause.source = newest.source AND pause.switched_to = 'paused'
              AND pause.at_ms <= newest.at_ms
        ) END AS paused_at_ms,
        CASE newest.switched_to WHEN 'paused' THEN NULL ELSE newest.at_ms END AS resumed_at_ms
    FROM source_switches AS newest
    WHERE newest.source IN ('meet', 'slack-huddle')
      AND NOT EXISTS (
          SELECT 1 FROM source_switches AS later
          WHERE later.source = newest.source
            AND (later.at_ms, later.id) > (newest.at_ms, newest.id)
      )
) WHERE paused_at_ms IS NOT NULL;
DROP TABLE source_switches;
CREATE TABLE declined_sessions (
    session_id     TEXT PRIMARY KEY,
    started_at_ms  INTEGER NOT NULL,
    declined_at_ms INTEGER NOT NULL
);
INSERT INTO declined_sessions (session_id, started_at_ms, declined_at_ms)
SELECT starts.stream_key, MIN(starts.started_at_ms), CAST(unixepoch('now', 'subsec') * 1000 AS INTEGER)
FROM (
    SELECT stream_key, CAST(unixepoch(CASE WHEN json_valid(body)
            AND json_extract(body, '$.event.kind') = 'call_started'
        THEN json_extract(body, '$.event.at') END, 'subsec') * 1000 AS INTEGER) AS started_at_ms
    FROM outbox WHERE source = 'meet'
) AS starts
JOIN source_pauses AS pause ON pause.source = 'meet'
WHERE starts.started_at_ms >= pause.paused_at_ms
  AND (pause.resumed_at_ms IS NULL OR starts.started_at_ms < pause.resumed_at_ms)
GROUP BY starts.stream_key;
",
];

pub fn migrate(connection: &mut Connection) -> Result<(), OutboxError> {
    let supported = i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX);
    let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if found > supported {
        return Err(OutboxError::SchemaTooNew { found, supported });
    }
    let applied = usize::try_from(found).unwrap_or(0);
    for (index, migration) in MIGRATIONS.iter().enumerate().skip(applied) {
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Another process may have migrated while this one waited for the lock.
        let current: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if usize::try_from(current).unwrap_or(0) > index {
            continue;
        }
        transaction.execute_batch(migration)?;
        transaction.pragma_update(
            None,
            "user_version",
            i64::try_from(index + 1).unwrap_or(i64::MAX),
        )?;
        transaction.commit()?;
    }
    Ok(())
}
