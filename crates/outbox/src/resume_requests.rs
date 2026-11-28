//! Resume requests: the desktop asks the host to resume a Meet session the menu stopped. A
//! Resume supersedes the session's stop requests, so the host relays only the newest of the two.
//! Each row also bounds the stretch between the Stop and the Resume, and the host's gate refuses
//! content captured in it (decision 104), also from a tab that never heard the Stop and sends
//! its lines after the Resume. So a row the extension applied stays until it is pruned.

use jiff::Timestamp;
use rusqlite::params;

use crate::stop_requests::{drop_unsent_content, earliest_stop_of};
use crate::{JUDGED_STARTS_SPAN, Outbox, OutboxError};

// Rows the extension applied still bound their stretch for the gate. A line waits in a tab or
// worker queue for at most a host outage, so the newest rows are enough. An owed row is kept until
// its session's judgement lapses (`JUDGED_STARTS_SPAN`), since a host may still take it; after
// that the gate refuses the session's lines as unjudged, so the row bounds nothing.
const KEPT_APPLIED_REQUESTS: i64 = 100;

/// The newest Resume of one session that the extension has not confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeRequest {
    pub session_id: String,
    /// The id the host sends with the resume and the extension echoes. A later Resume of the
    /// same session gets a higher id.
    pub request_id: i64,
}

impl Outbox {
    /// Records that the user resumed `session_id` in the desktop app at `resumed_at` after a Stop
    /// pressed at `stopped_at`, and drops the session's stop requests. The stretch starts at the
    /// earlier of `stopped_at` and the oldest stop request. The same write drops the session's
    /// unsent content of the stretch (`is_content` as for `request_stop`): the gate may have let a
    /// line in after its check and before the stop request, and once the server's Stop is dropped
    /// unsent nothing else withholds it. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error, `CorruptStopRequest` for a stop time out of range, or
    /// `CorruptRow` for a row whose time does not read.
    pub fn request_resume(
        &self,
        session_id: &str,
        stopped_at: Timestamp,
        resumed_at: Timestamp,
        is_content: impl Fn(&str) -> bool,
    ) -> Result<(), OutboxError> {
        self.write(|transaction| {
            let stretch_start = earliest_stop_of(transaction, session_id)?
                .map_or(stopped_at, |requested| requested.min(stopped_at));
            let resumed_at = resumed_at.max(stretch_start);
            drop_unsent_content(
                transaction,
                session_id,
                (stretch_start, resumed_at),
                &is_content,
            )?;
            transaction.execute(
                "DELETE FROM stop_requests WHERE session_id = ?1",
                params![session_id],
            )?;
            transaction.execute(
                "INSERT INTO resume_requests (session_id, stopped_at_ms, resumed_at_ms, relay)
                 VALUES (?1, ?2, ?3, 'owed')",
                params![
                    session_id,
                    stretch_start.as_millisecond(),
                    resumed_at.as_millisecond()
                ],
            )?;
            let lapsed_before_ms = resumed_at
                .checked_sub(JUDGED_STARTS_SPAN)
                .map_or(i64::MIN, Timestamp::as_millisecond);
            transaction.execute(
                "DELETE FROM resume_requests
                 WHERE resumed_at_ms < ?2
                    OR (relay = 'applied' AND id NOT IN (
                        SELECT id FROM resume_requests WHERE relay = 'applied'
                        ORDER BY id DESC LIMIT ?1))",
                params![KEPT_APPLIED_REQUESTS, lapsed_before_ms],
            )?;
            Ok(())
        })
    }

    /// The newest unconfirmed Resume of each session in `held` that has no stop request since.
    /// A stop request written after the Resume is the newer wish, so the host relays that.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn resume_requests_for(&self, held: &[String]) -> Result<Vec<ResumeRequest>, OutboxError> {
        if held.is_empty() {
            return Ok(Vec::new());
        }
        self.read(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT session_id, MAX(id) FROM resume_requests AS resume
                 WHERE relay = 'owed' AND NOT EXISTS (
                     SELECT 1 FROM stop_requests AS stop WHERE stop.session_id = resume.session_id)
                 GROUP BY session_id ORDER BY MAX(id)",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok(ResumeRequest {
                        session_id: row.get(0)?,
                        request_id: row.get(1)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows
                .into_iter()
                .filter(|request| held.contains(&request.session_id))
                .collect())
        })
    }

    /// The extension applied `request_id`: it and every older Resume of the session are no
    /// longer relayed. Their stretches still hold for the gate.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn forget_resume_request(&self, request: &ResumeRequest) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "UPDATE resume_requests SET relay = 'applied' WHERE session_id = ?1 AND id <= ?2",
                params![request.session_id, request.request_id],
            )?;
            Ok(())
        })
    }

    /// Whether `captured_at` falls between a Stop of `session_id` and the Resume that followed it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn is_between_stop_and_resume(
        &self,
        session_id: &str,
        captured_at: Timestamp,
    ) -> Result<bool, OutboxError> {
        let captured_ms = captured_at.as_millisecond();
        self.read(|transaction| {
            Ok(transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM resume_requests WHERE session_id = ?1
                     AND stopped_at_ms <= ?2 AND ?2 < resumed_at_ms)",
                params![session_id, captured_ms],
                |row| row.get::<_, bool>(0),
            )?)
        })
    }

    /// Whether the span `from..until` of `session_id` meets a Stop-to-Resume stretch: a video
    /// fragment that holds any frame of the stretch is refused whole (decision 104).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn overlaps_stop_stretch(
        &self,
        session_id: &str,
        (from, until): (Timestamp, Timestamp),
    ) -> Result<bool, OutboxError> {
        self.read(|transaction| {
            Ok(transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM resume_requests WHERE session_id = ?1
                     AND stopped_at_ms <= ?3 AND ?2 < resumed_at_ms)",
                params![session_id, from.as_millisecond(), until.as_millisecond()],
                |row| row.get::<_, bool>(0),
            )?)
        })
    }

    /// Whether `session_id` has any Stop-to-Resume stretch stored. Content with no capture time
    /// cannot be placed outside one, so the gate refuses it for such a session (decision 104).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn has_stop_stretch(&self, session_id: &str) -> Result<bool, OutboxError> {
        self.read(|transaction| {
            Ok(transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM resume_requests WHERE session_id = ?1)",
                params![session_id],
                |row| row.get::<_, bool>(0),
            )?)
        })
    }
}
