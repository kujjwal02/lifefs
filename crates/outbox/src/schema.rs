//! Migrations, tracked in `PRAGMA user_version`. One step per entry. `rusqlite_migration` is not a
//! workspace dependency and six small tables do not justify adding it.

use rusqlite::Connection;

use crate::OutboxError;

const MIGRATIONS: [&str; 11] = [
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
    // A pause stops new calls only (decision 72), so pause spans per device source replace the
    // switch log. A resume closes its span and keeps it, so a call start that arrives late is
    // still judged by the span it fell in. A Meet session keeps its judgement for its life. Each
    // Meet session in the outbox is judged here, since an earlier build stored it unjudged: a
    // session whose start fell in a pause is declined and its rows go, and any other records,
    // also one whose start row is gone. The huddle reader's cursor moves here from the server, so
    // a declined huddle stays declined while the server is down.
    "
CREATE TABLE source_pause_spans (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    source        TEXT NOT NULL,
    paused_at_ms  INTEGER NOT NULL,
    resumed_at_ms INTEGER
);
CREATE UNIQUE INDEX source_pause_spans_one_open ON source_pause_spans (source)
    WHERE resumed_at_ms IS NULL;
INSERT INTO source_pause_spans (source, paused_at_ms, resumed_at_ms)
SELECT pause.source, pause.at_ms, (
    SELECT MIN(resume.at_ms) FROM source_switches AS resume
    WHERE resume.source = pause.source AND resume.switched_to = 'recording'
      AND (resume.at_ms, resume.id) > (pause.at_ms, pause.id)
)
FROM (
    SELECT id, source, switched_to, at_ms,
        LAG(switched_to) OVER (PARTITION BY source ORDER BY at_ms, id) AS switched_before
    FROM source_switches WHERE source IN ('meet', 'slack-huddle')
) AS pause
WHERE pause.switched_to = 'paused'
  AND (pause.switched_before IS NULL OR pause.switched_before <> 'paused')
ORDER BY pause.source, pause.at_ms, pause.id;
DROP TABLE source_switches;
CREATE TABLE session_judgements (
    session_id   TEXT PRIMARY KEY,
    admission    TEXT NOT NULL CHECK (admission IN ('record', 'decline')),
    judged_at_ms INTEGER NOT NULL,
    meeting_code TEXT,
    started_at_ms INTEGER
);
CREATE INDEX session_judgements_by_meeting ON session_judgements (meeting_code, admission);
INSERT INTO session_judgements (session_id, admission, judged_at_ms, meeting_code, started_at_ms)
SELECT sessions.stream_key,
    CASE WHEN EXISTS (
        SELECT 1 FROM source_pause_spans AS pause
        WHERE pause.source = 'meet' AND sessions.started_at_ms >= pause.paused_at_ms
          AND (pause.resumed_at_ms IS NULL OR sessions.started_at_ms < pause.resumed_at_ms)
    ) THEN 'decline' ELSE 'record' END,
    CAST(unixepoch('now', 'subsec') * 1000 AS INTEGER),
    sessions.meeting_code,
    sessions.started_at_ms
FROM (
    SELECT stream_key, MIN(CAST(unixepoch(CASE WHEN json_valid(body)
            AND json_extract(body, '$.event.kind') = 'call_started'
        THEN json_extract(body, '$.event.at') END, 'subsec') * 1000 AS INTEGER)) AS started_at_ms,
        MIN(CASE WHEN json_valid(body) AND json_extract(body, '$.event.kind') = 'call_started'
        THEN json_extract(body, '$.event.meeting_code') END) AS meeting_code
    FROM outbox WHERE source = 'meet' GROUP BY stream_key
) AS sessions;
DELETE FROM outbox WHERE source = 'meet' AND stream_key IN (
    SELECT session_id FROM session_judgements WHERE admission = 'decline'
);
CREATE TABLE reader_states (
    source       TEXT PRIMARY KEY,
    reader_state TEXT NOT NULL CHECK (json_valid(reader_state))
);
",
    // A Meet tab video that waits for a click asks the desktop to press the extension's shortcut
    // (decision 91). The host writes the request, the desktop counts its presses on it.
    "
CREATE TABLE click_requests (
    session_id         TEXT PRIMARY KEY,
    browser_pid        INTEGER NOT NULL,
    requested_at_ms    INTEGER NOT NULL,
    presses            INTEGER NOT NULL DEFAULT 0,
    last_pressed_at_ms INTEGER,
    CHECK ((presses = 0) = (last_pressed_at_ms IS NULL))
);
",
    // The last hello the extension sent through the host, so the app can tell whether the
    // extension reaches it. One row: the latest hello from any browser wins.
    "
CREATE TABLE extension_hellos (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    extension_version TEXT,
    browser           TEXT,
    protocol          INTEGER NOT NULL,
    seen_at_ms        INTEGER NOT NULL
);
",
    // The menu's Resume of a Meet session it stopped. The host relays the newest one to the
    // extension, and its gate refuses content captured between the Stop and the Resume
    // (decision 104), so an applied row stays until it is pruned.
    "
CREATE TABLE resume_requests (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id    TEXT NOT NULL,
    stopped_at_ms INTEGER NOT NULL,
    resumed_at_ms INTEGER NOT NULL,
    relay         TEXT NOT NULL CHECK (relay IN ('owed', 'applied')),
    CHECK (stopped_at_ms <= resumed_at_ms)
);
CREATE INDEX resume_requests_by_session ON resume_requests (session_id, id);
",
    // A stop request holds the press time in Unix milliseconds, the form of the resume stretch
    // bounds, so the gate refuses content from the press rather than from the write. The table is
    // altered in place, so the ids and the id sequence the extension echoes stay. A text this
    // build cannot read keeps the stop from the migration's time rather than dropping it.
    "
ALTER TABLE stop_requests ADD COLUMN stopped_at_ms INTEGER NOT NULL DEFAULT 0;
UPDATE stop_requests SET stopped_at_ms = CAST(ROUND(
    (COALESCE(julianday(requested_at), julianday('now')) - 2440587.5) * 86400000) AS INTEGER);
ALTER TABLE stop_requests DROP COLUMN requested_at;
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
