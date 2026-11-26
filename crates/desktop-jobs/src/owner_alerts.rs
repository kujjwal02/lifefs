//! The owner alerts the app has announced, kept in the queue file so an app start does not
//! announce one again. The app owns the rule of which alerts to announce; this module keeps its
//! answer.

use std::collections::BTreeSet;

use rusqlite::TransactionBehavior;

use crate::error::DesktopJobError;
use crate::job::{DesktopJobId, JobFailure, OwnerAction};
use crate::queue::DesktopJobQueue;

/// What the owner was told about one job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OwnerAlert {
    /// The job waits on the owner's action.
    Wait(OwnerAction),
    /// The job finished without speakers: the speaker models folder did not read.
    SpeakerModelsUnreadable,
    /// The job failed with `JobFailure`.
    Failed(JobFailure),
}

/// The stored name of `SpeakerModelsUnreadable`. Owner action names are snake case with no dot,
/// so the `skip.` prefix keeps it apart from every action, a later one included.
const SPEAKER_MODELS_UNREADABLE: &str = "skip.speaker_models_unreadable";

/// The prefix of a `Failed` alert's stored name, before the failure's serde name.
const FAILED_PREFIX: &str = "failed.";

impl OwnerAlert {
    /// The alert's name in the `owner_alerts` table.
    fn stored_name(self) -> String {
        match self {
            Self::Wait(action) => action.as_str().to_owned(),
            Self::SpeakerModelsUnreadable => SPEAKER_MODELS_UNREADABLE.to_owned(),
            Self::Failed(failure) => format!("{FAILED_PREFIX}{}", failure.as_str()),
        }
    }
}

/// One alert the owner was told about, by job.
pub type AnnouncedAlert = (DesktopJobId, OwnerAlert);

impl DesktopJobQueue {
    /// Every alert the app has announced and still holds. A row a newer build wrote, with an
    /// alert this build does not know, is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn announced_owner_alerts(&self) -> Result<BTreeSet<AnnouncedAlert>, DesktopJobError> {
        let connection = self.lock();
        let mut statement = connection.prepare("SELECT job_id, action FROM owner_alerts")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, DesktopJobId>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(job_id, alert)| Some((job_id, alert_of(&alert)?)))
            .collect())
    }

    /// Stores `alerts` as the announced alerts, in place of the ones stored before.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn keep_announced_owner_alerts(
        &self,
        alerts: &BTreeSet<AnnouncedAlert>,
    ) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute("DELETE FROM owner_alerts", [])?;
        for (job_id, alert) in alerts {
            transaction.execute(
                "INSERT INTO owner_alerts (job_id, action) VALUES (?1, ?2)",
                rusqlite::params![job_id, alert.stored_name()],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

/// The alert a row names. Serde reads an action's or a failure's name as the job state does, so
/// a new action or failure needs no change here. A name this build does not know gives `None`.
fn alert_of(text: &str) -> Option<OwnerAlert> {
    if text == SPEAKER_MODELS_UNREADABLE {
        return Some(OwnerAlert::SpeakerModelsUnreadable);
    }
    if let Some(failure) = text.strip_prefix(FAILED_PREFIX) {
        return serde_json::from_value(serde_json::Value::String(failure.to_owned()))
            .ok()
            .map(OwnerAlert::Failed);
    }
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .ok()
        .map(OwnerAlert::Wait)
}
