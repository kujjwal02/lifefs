//! Stop requests: the desktop asks the host to stop a Meet session the tab still captures. The
//! desktop writes, the host polls. Both are different processes on the same file, and a second
//! Chrome profile runs a second host, so each host reads only the sessions it holds and removes a
//! request only after the extension confirmed it stored the stop.

use jiff::Timestamp;
use rusqlite::params;

use crate::{Outbox, OutboxError, OutboxId};

// A request whose session no host holds (the tab closed first) is never taken. The newest ones
// are kept so the table stays small.
const KEPT_REQUESTS: i64 = 100;

/// One session to stop, and the stored requests that asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopRequest {
    pub session_id: String,
    request_ids: Vec<i64>,
}

impl StopRequest {
    /// The id the host sends with the stop and the extension echoes: the newest request's. A
    /// later Stop of the same session gets a higher id, so the extension can tell a repeat of
    /// a stop it applied from a new one.
    #[must_use]
    pub fn request_id(&self) -> i64 {
        self.request_ids.iter().copied().max().unwrap_or_default()
    }
}

impl Outbox {
    /// Records that the user stopped `session_id` in the desktop app at `stopped_at`, the press.
    /// The gate refuses content captured from that instant, not from this write, so a Stop owed
    /// across an outage still covers what the tab captured since the press (decision 104). The
    /// same write drops the session's unsent content captured since the press, which the gate
    /// let in before the request existed. `is_content` is the host's rule of which bodies carry
    /// content. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptRow` for a row whose time does not read.
    pub fn request_stop(
        &self,
        session_id: &str,
        stopped_at: Timestamp,
        is_content: impl Fn(&str) -> bool,
    ) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO stop_requests (session_id, stopped_at_ms) VALUES (?1, ?2)",
                params![session_id, stopped_at.as_millisecond()],
            )?;
            drop_unsent_content(
                transaction,
                session_id,
                (stopped_at, Timestamp::MAX),
                &is_content,
            )?;
            transaction.execute(
                "DELETE FROM stop_requests
                 WHERE id NOT IN (SELECT id FROM stop_requests ORDER BY id DESC LIMIT ?1)",
                params![KEPT_REQUESTS],
            )?;
            Ok(())
        })
    }

    /// The stop requests for sessions in `held`, oldest first, one per session. They stay stored
    /// until `forget_stop_request`, so a stop the extension never confirmed goes out again from
    /// the next host.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn stop_requests_for(&self, held: &[String]) -> Result<Vec<StopRequest>, OutboxError> {
        if held.is_empty() {
            return Ok(Vec::new());
        }
        // A read: the poll runs each second and writes nothing, so it must not take the write lock.
        self.read(|transaction| {
            let mut statement =
                transaction.prepare("SELECT id, session_id FROM stop_requests ORDER BY id")?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut requests: Vec<StopRequest> = Vec::new();
            for (id, session_id) in rows {
                if !held.contains(&session_id) {
                    continue;
                }
                match requests
                    .iter_mut()
                    .find(|request| request.session_id == session_id)
                {
                    Some(request) => request.request_ids.push(id),
                    None => requests.push(StopRequest {
                        session_id,
                        request_ids: vec![id],
                    }),
                }
            }
            Ok(requests)
        })
    }

    /// The earliest Stop press of `session_id` the extension has not confirmed.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptStopRequest` for a time out of `Timestamp`'s range.
    pub fn stop_requested_at(&self, session_id: &str) -> Result<Option<Timestamp>, OutboxError> {
        self.read(|transaction| earliest_stop_of(transaction, session_id))
    }

    /// Removes a request the extension confirmed it applied.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn forget_stop_request(&self, request: &StopRequest) -> Result<(), OutboxError> {
        self.write(|transaction| {
            for id in &request.request_ids {
                transaction.execute("DELETE FROM stop_requests WHERE id = ?1", params![id])?;
            }
            Ok(())
        })
    }
}

/// The earliest Stop press of `session_id` among its stored requests.
pub(crate) fn earliest_stop_of(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
) -> Result<Option<Timestamp>, OutboxError> {
    let earliest_ms: Option<i64> = transaction.query_row(
        "SELECT MIN(stopped_at_ms) FROM stop_requests WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    earliest_ms
        .map(|ms| Timestamp::from_millisecond(ms).map_err(|_| OutboxError::CorruptStopRequest))
        .transpose()
}

/// Deletes the Meet rows of `session_id` not sent yet whose body `is_content` says carries content
/// and whose time falls in `from..until`. The host stored them before it heard of the Stop, and
/// its gate refuses such content (decision 104). A row's time is its capture time, or its arrival
/// for a body with none, which the gate refuses while a Stop waits. A row the drainer is sending
/// is left: its upload is under way.
pub(crate) fn drop_unsent_content(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
    (from, until): (Timestamp, Timestamp),
    is_content: &dyn Fn(&str) -> bool,
) -> Result<(), OutboxError> {
    let mut unsent = transaction.prepare(
        "SELECT id, observed_at, body FROM outbox
         WHERE source = 'meet' AND stream_key = ?1 AND state IN ('pending', 'rejected')",
    )?;
    let rows = unsent
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut delete = transaction.prepare("DELETE FROM outbox WHERE id = ?1")?;
    for (id, observed_at, body) in rows {
        let observed_at =
            observed_at
                .parse::<Timestamp>()
                .map_err(|error| OutboxError::CorruptRow {
                    id: OutboxId::from_row(id),
                    field: "observed_at",
                    reason: error.to_string(),
                })?;
        if from <= observed_at && observed_at < until && is_content(&body) {
            delete.execute(params![id])?;
        }
    }
    Ok(())
}
