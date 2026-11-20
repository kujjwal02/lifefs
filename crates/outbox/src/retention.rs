//! How long a sent row stays. A sent row is kept so a producer that restarts can read what it
//! already handed over (a huddle resume, the first Meet read), and both read a stream that is
//! live now. No stream lives for days, so a row older than `KEPT_SENT` has no reader.

use jiff::{SignedDuration, Timestamp};
use rusqlite::params;

use crate::{Outbox, OutboxError};

/// Far above the longest call. A forgotten voice's vectors in a sent `call-audio` row are gone
/// within this time.
const KEPT_SENT: SignedDuration = SignedDuration::from_hours(48);

impl Outbox {
    /// Deletes sent rows enqueued more than `KEPT_SENT` before `now` and returns how many. A
    /// pending, sending or rejected row is never deleted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn prune_sent(&self, now: Timestamp) -> Result<u64, OutboxError> {
        let Ok(cutoff) = now.checked_sub(KEPT_SENT) else {
            return Ok(0);
        };
        // The stored text varies in fraction digits, so this bound is good to a second.
        self.write(|transaction| {
            let deleted = transaction.execute(
                "DELETE FROM outbox WHERE state = 'sent' AND enqueued_at < ?1",
                params![cutoff.to_string()],
            )?;
            Ok(deleted as u64)
        })
    }
}
