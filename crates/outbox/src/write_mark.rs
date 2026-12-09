//! A cheap test for "did anyone write the outbox since I last looked". The native host is
//! another process, so a reader in the app cannot hear its commits. SQLite's `data_version`
//! moves whenever another connection commits, and reading it touches only the WAL index in
//! shared memory. A reader that wants every writer, the app's own included, opens a connection
//! of its own for the mark.

use crate::{Outbox, OutboxError};

/// Where the commits of every other connection stood at one read. Only equality means anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteMark(i64);

impl Outbox {
    /// The mark now. Two marks from this handle differ when another connection committed between
    /// the two reads.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn write_mark(&self) -> Result<WriteMark, OutboxError> {
        let version = self
            .lock()
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(WriteMark(version))
    }
}
