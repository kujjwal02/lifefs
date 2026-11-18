//! Stop requests: the desktop asks the host to stop a Meet session the tab still captures. The
//! desktop writes, the host polls. Both are different processes on the same file.

use jiff::Timestamp;
use rusqlite::params;

use crate::{Outbox, OutboxError};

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
            Ok(())
        })
    }

    /// Removes every stop request and returns the session ids, oldest first, once each.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn take_stop_requests(&self) -> Result<Vec<String>, OutboxError> {
        self.write(|transaction| {
            let mut statement =
                transaction.prepare("DELETE FROM stop_requests RETURNING session_id, id")?;
            let mut rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(1)?, row.get::<_, String>(0)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.sort();
            let mut session_ids: Vec<String> = Vec::new();
            for (_, session_id) in rows {
                if !session_ids.contains(&session_id) {
                    session_ids.push(session_id);
                }
            }
            Ok(session_ids)
        })
    }
}
