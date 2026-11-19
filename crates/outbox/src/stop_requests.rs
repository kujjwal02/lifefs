//! Stop requests: the desktop asks the host to stop a Meet session the tab still captures. The
//! desktop writes, the host polls. Both are different processes on the same file, and a second
//! Chrome profile runs a second host, so each host reads only the sessions it holds and removes a
//! request only after the extension confirmed it stored the stop.

use jiff::Timestamp;
use rusqlite::params;

use crate::{Outbox, OutboxError};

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
    /// Records that the user stopped `session_id` in the desktop app. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn request_stop(&self, session_id: &str) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO stop_requests (session_id, requested_at) VALUES (?1, ?2)",
                params![session_id, Timestamp::now().to_string()],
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
        self.write(|transaction| {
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

    /// When the user first asked to stop `session_id`, while the extension has not confirmed it.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptStopRequest` for a time this build cannot read.
    pub fn stop_requested_at(&self, session_id: &str) -> Result<Option<Timestamp>, OutboxError> {
        self.write(|transaction| {
            let mut statement = transaction
                .prepare("SELECT requested_at FROM stop_requests WHERE session_id = ?1")?;
            let texts = statement
                .query_map(params![session_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            // The text forms vary in fraction digits, so the times compare parsed, not in SQL.
            let mut earliest: Option<Timestamp> = None;
            for text in texts {
                let at = text
                    .parse::<Timestamp>()
                    .map_err(|_| OutboxError::CorruptStopRequest)?;
                earliest = Some(earliest.map_or(at, |known| known.min(at)));
            }
            Ok(earliest)
        })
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
