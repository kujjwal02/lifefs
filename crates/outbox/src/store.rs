use std::path::Path;
use std::str::FromStr as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::SourceKind;
use rusqlite::{Connection, Row, Transaction, TransactionBehavior, params};

use crate::entry::{OutboxEvent, RowFault};
use crate::row_state::{ids_in_state, set_state};
use crate::{OutboxError, OutboxId, schema};

// The host and the drainer wait on each other's commits for a few milliseconds at most.
const LOCK_WAIT: Duration = Duration::from_secs(5);
// SQLite skips the busy handler when two connections race to switch the file to WAL, because
// waiting could deadlock. The loser gets `SQLITE_BUSY` at once, so `open` retries it.
const OPEN_RETRY_PAUSE: Duration = Duration::from_millis(10);

/// What `POST /observations` takes, plus the source kind it goes under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpload {
    pub source: SourceKind,
    /// The source's own id, unique within the source: `<session_id>:<seq>` for Meet.
    pub external_id: String,
    /// Groups the observations of one stream, such as one Meet session.
    pub stream_key: String,
    pub observed_at: Timestamp,
    /// A JSON object, kept byte for byte: the server hashes the exact bytes.
    pub body: String,
}

/// A row of one stream as the outbox holds it, in any state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRow {
    pub external_id: String,
    pub body: String,
}

/// What `enqueue_checked` did with an upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Enqueue {
    /// A new row.
    Stored(OutboxId),
    /// The row already held these bytes, so nothing changed.
    Resent(OutboxId),
    /// Another line holds the key with other bytes. The upload was not stored.
    KeyTaken(OutboxId),
}

/// A row a drainer holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedUpload {
    pub id: OutboxId,
    pub upload: PendingUpload,
    /// How many uploads of this row failed before this claim. A server outage does not count.
    pub failed_attempts: u32,
}

/// The outbox file. Safe to share between threads.
pub struct Outbox {
    connection: Mutex<Connection>,
}

impl Outbox {
    /// Opens the file, creating it and its folder when absent, and migrates it.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CreateFolder` when the folder cannot be made.
    pub fn open(path: &Path) -> Result<Self, OutboxError> {
        if let Some(folder) = path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            std::fs::create_dir_all(folder).map_err(OutboxError::CreateFolder)?;
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(LOCK_WAIT)?;
        let deadline = std::time::Instant::now() + LOCK_WAIT;
        loop {
            match prepare_file(&mut connection) {
                Err(OutboxError::Sqlite(error))
                    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(OPEN_RETRY_PAUSE);
                }
                done => break done?,
            }
        }
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Stores the upload and commits before it returns. The caller acks its producer only after
    /// `Ok` (decision 8). A second upload with the same source and `external_id` stores nothing
    /// and returns the first row's id, so a producer may resend after a reconnect. A second
    /// upload whose bytes differ is logged as `outbox.key_taken` and the first row's id
    /// returned.
    ///
    /// # Errors
    ///
    /// Returns `InvalidUpload` naming the field, or the database error.
    pub fn enqueue(&self, upload: PendingUpload) -> Result<OutboxId, OutboxError> {
        let source = upload.source;
        match self.enqueue_checked(upload)? {
            Enqueue::Stored(id) | Enqueue::Resent(id) => Ok(id),
            Enqueue::KeyTaken(id) => {
                // The key is the producer's own id (a session and a seq), never content.
                tracing::warn!(
                    error.kind = "outbox.key_taken",
                    source.kind = source.to_string(),
                    "an upload reused a stored key with other bytes, so it was not stored"
                );
                Ok(id)
            }
        }
    }

    /// As `enqueue`, and says whether the row is new, a resend of the same bytes, or a new line
    /// under a key another line holds. Only `Stored` and `Resent` mean the upload is kept.
    ///
    /// # Errors
    ///
    /// Returns `InvalidUpload` naming the field, or the database error.
    fn enqueue_checked(&self, upload: PendingUpload) -> Result<Enqueue, OutboxError> {
        check_upload(&upload)?;
        let PendingUpload {
            source,
            external_id,
            stream_key,
            observed_at,
            body,
        } = upload;
        let source: &'static str = source.into();
        self.write(|transaction| {
            let inserted = transaction.execute(
                "INSERT INTO outbox (source, external_id, stream_key, observed_at, body, state, enqueued_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)
                 ON CONFLICT (source, external_id) DO NOTHING",
                params![
                    source,
                    external_id,
                    stream_key,
                    observed_at.to_string(),
                    body,
                    Timestamp::now().to_string(),
                ],
            )?;
            let (id, stored_body): (i64, String) = transaction.query_row(
                "SELECT id, body FROM outbox WHERE source = ?1 AND external_id = ?2",
                params![source, external_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let id = OutboxId::from_row(id);
            Ok(match (inserted, stored_body == body) {
                (0, true) => Enqueue::Resent(id),
                (0, false) => Enqueue::KeyTaken(id),
                _ => Enqueue::Stored(id),
            })
        })
    }

    /// Every row of one stream, oldest first, in any state. Sent rows stay for `KEPT_SENT`, so a
    /// producer that restarts reads here what it already handed over.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn stream_rows(
        &self,
        source: SourceKind,
        stream_key: &str,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let source: &'static str = source.into();
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT external_id, body FROM outbox WHERE source = ?1 AND stream_key = ?2 ORDER BY id",
        )?;
        let rows = statement.query_map(params![source, stream_key], |row| {
            Ok(StoredRow {
                external_id: row.get(0)?,
                body: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest `max` rows of one stream, newest first, in any state.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn newest_stream_rows(
        &self,
        source: SourceKind,
        stream_key: &str,
        max: usize,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let source: &'static str = source.into();
        let max = i64::try_from(max).unwrap_or(i64::MAX);
        let connection = self.lock();
        let mut statement = connection.prepare_cached(
            "SELECT external_id, body FROM outbox WHERE source = ?1 AND stream_key = ?2
             ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![source, stream_key, max], |row| {
            Ok(StoredRow {
                external_id: row.get(0)?,
                body: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Takes up to `max` pending rows that are due, oldest first, and marks them `Sending`. A row
    /// put off by `defer` waits, and later rows of its session wait with it, so a session's lines
    /// stay in order; other sessions go on. When an upload fails mid-batch, `defer` takes back
    /// the session's later rows.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptRow` for a row it cannot read.
    pub fn claim_batch(&self, max: usize) -> Result<Vec<ClaimedUpload>, OutboxError> {
        let limit = i64::try_from(max).unwrap_or(i64::MAX);
        self.write(|transaction| {
            let mut claimed = Vec::new();
            {
                let mut statement = transaction.prepare(
                    "SELECT id, source, external_id, stream_key, observed_at, body, failed_attempts
                     FROM outbox
                     WHERE state = 'pending' AND due_at_ms <= ?2
                       AND NOT EXISTS (
                           SELECT 1 FROM outbox AS earlier
                           WHERE earlier.source = outbox.source
                             AND earlier.stream_key = outbox.stream_key
                             AND earlier.id < outbox.id
                             AND earlier.state = 'pending' AND earlier.due_at_ms > ?2)
                     ORDER BY id LIMIT ?1",
                )?;
                let mut rows =
                    statement.query(params![limit, Timestamp::now().as_millisecond()])?;
                while let Some(row) = rows.next()? {
                    claimed.push(read_claimed(row)?);
                }
            }
            for upload in &claimed {
                set_state(transaction, upload.id, OutboxEvent::Claimed)?;
            }
            Ok(claimed)
        })
    }

    /// Marks rows the server stored.
    ///
    /// # Errors
    ///
    /// Returns `UnknownId`, `InvalidTransition` for a row that is not `Sending`, or the database
    /// error. Nothing changes on an error.
    pub fn mark_sent(&self, ids: &[OutboxId]) -> Result<(), OutboxError> {
        self.write(|transaction| {
            ids.iter()
                .try_for_each(|id| set_state(transaction, *id, OutboxEvent::Delivered))
        })
    }

    /// Marks a row the server refused for good. The row keeps its place in the file but no longer
    /// holds the rows behind it: `claim_batch` only reads `Pending` rows.
    ///
    /// # Errors
    ///
    /// As `mark_sent`.
    pub fn mark_rejected(&self, id: OutboxId, fault: RowFault) -> Result<(), OutboxError> {
        self.write(|transaction| set_state(transaction, id, OutboxEvent::Refused { fault }))
    }

    /// Gives rows back, due at once and with no failure counted: the server was down or refused
    /// the device, so the rows themselves did not fail.
    ///
    /// # Errors
    ///
    /// As `mark_sent`.
    pub fn release(&self, ids: &[OutboxId]) -> Result<(), OutboxError> {
        self.write(|transaction| {
            ids.iter()
                .try_for_each(|id| set_state(transaction, *id, OutboxEvent::TransportFailed))
        })
    }

    /// Returns every `Sending` row to `Pending`. The drainer calls it once at start, because no
    /// earlier drainer is alive. `open` never does it: the host opens the file while a drainer
    /// is running.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn requeue_interrupted(&self) -> Result<u64, OutboxError> {
        self.write(|transaction| {
            let ids = ids_in_state(transaction, "sending")?;
            for id in &ids {
                set_state(transaction, *id, OutboxEvent::Restarted)?;
            }
            Ok(ids.len() as u64)
        })
    }

    /// Rows waiting for a drainer.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn pending_count(&self) -> Result<u64, OutboxError> {
        self.count_in_state("pending")
    }

    /// Rows in any state, for the inspector and live checks. State names are those of
    /// `OutboxEntry::name`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn count_in_state(&self, state: &str) -> Result<u64, OutboxError> {
        let connection = self.lock();
        let count: i64 = connection.query_row(
            "SELECT COUNT(*) FROM outbox WHERE state = ?1",
            params![state],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    // IMMEDIATE takes the write lock at BEGIN, so two processes never fail on a late upgrade.
    pub(crate) fn write<T>(
        &self,
        body: impl FnOnce(&Transaction<'_>) -> Result<T, OutboxError>,
    ) -> Result<T, OutboxError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = body(&transaction)?;
        transaction.commit()?;
        Ok(value)
    }

    // DEFERRED takes no lock at BEGIN and a SELECT takes only the WAL read lock, so a poll never
    // waits for a writer in another process and never makes one wait. The transaction gives the
    // statements of one read the same snapshot. It rolls back on drop: there is nothing to commit.
    pub(crate) fn read<T>(
        &self,
        body: impl FnOnce(&Transaction<'_>) -> Result<T, OutboxError>,
    ) -> Result<T, OutboxError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        body(&transaction)
    }
}

fn prepare_file(connection: &mut Connection) -> Result<(), OutboxError> {
    // FULL: a commit survives power loss, not only a killed process.
    connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
    schema::migrate(connection)
}

fn check_upload(upload: &PendingUpload) -> Result<(), OutboxError> {
    let invalid = |field, reason: &str| OutboxError::InvalidUpload {
        field,
        reason: reason.to_owned(),
    };
    if upload.external_id.is_empty() {
        return Err(invalid("external_id", "must not be empty"));
    }
    if upload.stream_key.is_empty() {
        return Err(invalid("stream_key", "must not be empty"));
    }
    match serde_json::from_str::<serde_json::Value>(&upload.body) {
        Ok(serde_json::Value::Object(_)) => Ok(()),
        Ok(_) => Err(invalid("body", "must be a JSON object")),
        Err(error) => Err(OutboxError::InvalidUpload {
            field: "body",
            reason: error.to_string(),
        }),
    }
}

fn read_claimed(row: &Row<'_>) -> Result<ClaimedUpload, OutboxError> {
    let id = OutboxId::from_row(row.get(0)?);
    let corrupt = |field, reason: String| OutboxError::CorruptRow { id, field, reason };
    let source_text: String = row.get(1)?;
    let source =
        SourceKind::from_str(&source_text).map_err(|error| corrupt("source", error.to_string()))?;
    let observed_at_text: String = row.get(4)?;
    let observed_at = observed_at_text
        .parse::<Timestamp>()
        .map_err(|error| corrupt("observed_at", error.to_string()))?;
    let failed_attempts: i64 = row.get(6)?;
    Ok(ClaimedUpload {
        id,
        upload: PendingUpload {
            source,
            external_id: row.get(2)?,
            stream_key: row.get(3)?,
            observed_at,
            body: row.get(5)?,
        },
        failed_attempts: u32::try_from(failed_attempts).unwrap_or(u32::MAX),
    })
}
