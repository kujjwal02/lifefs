//! The history of a media record: every row of `call_media_transitions`, oldest first.

use jiff::Timestamp;
use lifefs_core::{CallId, CallMedia, CallMediaEvent};

use crate::{Error, Result, Store, clock};

/// What made one move of a media record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallMediaCause {
    /// A `step` with this event.
    Step(CallMediaEvent),
    /// Migration 20261121050000 moved a record with a bad Drive folder id from `archived` back
    /// to `finalized`. No `step` makes this move.
    ArchiveIdRepaired,
}

/// The `event` value of a repair row.
const ARCHIVE_ID_REPAIRED: &str = "archive_id_repaired";

/// One stored move of a media record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallMediaTransition {
    pub at: Timestamp,
    pub from: CallMedia,
    pub to: CallMedia,
    pub cause: CallMediaCause,
}

impl Store {
    /// Every move of the call's media record, oldest first. Empty for a call with no record.
    ///
    /// # Errors
    /// [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn call_media_transitions(&self, call: CallId) -> Result<Vec<CallMediaTransition>> {
        let rows = sqlx::query!(
            "SELECT at, from_state, to_state, event FROM call_media_transitions
             WHERE call_id = $1 ORDER BY at, id",
            call.as_uuid(),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let cause = if row.event == ARCHIVE_ID_REPAIRED {
                    CallMediaCause::ArchiveIdRepaired
                } else {
                    CallMediaCause::Step(row.event.parse::<CallMediaEvent>()?)
                };
                Ok(CallMediaTransition {
                    at: clock::from_db(row.at, "call_media_transitions.at")?,
                    from: row.from_state.parse::<CallMedia>()?,
                    to: row.to_state.parse::<CallMedia>()?,
                    cause,
                })
            })
            .collect::<std::result::Result<_, Error>>()
    }
}
