//! The owner waits the app has announced, kept in the queue file so an app start does not
//! announce a wait again. The app owns the rule of which waits to announce; this module keeps
//! its answer.

use std::collections::BTreeSet;

use rusqlite::TransactionBehavior;

use crate::error::DesktopJobError;
use crate::job::{DesktopJobId, OwnerAction};
use crate::queue::DesktopJobQueue;

/// One wait the owner was told about: the job and the action it waited on.
pub type AnnouncedWait = (DesktopJobId, OwnerAction);

impl DesktopJobQueue {
    /// Every wait the app has announced and still holds. A row a newer build wrote, with an
    /// action this build does not know, is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn announced_owner_waits(&self) -> Result<BTreeSet<AnnouncedWait>, DesktopJobError> {
        let connection = self.lock();
        let mut statement = connection.prepare("SELECT job_id, action FROM owner_alerts")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, DesktopJobId>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(job_id, action)| Some((job_id, action_of(&action)?)))
            .collect())
    }

    /// Stores `waits` as the announced waits, in place of the ones stored before.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn keep_announced_owner_waits(
        &self,
        waits: &BTreeSet<AnnouncedWait>,
    ) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute("DELETE FROM owner_alerts", [])?;
        for (job_id, action) in waits {
            transaction.execute(
                "INSERT INTO owner_alerts (job_id, action) VALUES (?1, ?2)",
                rusqlite::params![job_id, action.as_str()],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

/// The action a row names. Serde reads the name as the job state does, so a new action needs no
/// change here. A name this build does not know gives `None`.
fn action_of(text: &str) -> Option<OwnerAction> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
}
