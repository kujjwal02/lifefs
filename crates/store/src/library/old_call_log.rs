//! The raw call log of a meeting imported from the old meeting-capture app (decision 96). The
//! importer stores the log's path under that app's data folder, `browser-calls/<stem>.jsonl` or
//! `huddles/<stem>.jsonl`. The meeting purge lists the log for the desktop once the content is
//! erased, and the meeting is not purged until the desktop reports the file gone. The report is
//! an `old_call_log_erased` transition that keeps the meeting at `content_erased`.

use lifefs_core::MeetingId;
use sqlx::PgConnection;

use super::delete::{locked_erasure, record_transition, refused};
use super::erasure::{self, MeetingErasure, MeetingErasureEvent};
use crate::{Result, Store, clock};

/// A Meet or huddle log the desktop must delete from the old app's data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldCallLogErase {
    pub meeting: MeetingId,
    /// `browser-calls/<file>` or `huddles/<file>`, relative to that data folder.
    pub input_file: String,
}

/// What a desktop's report of an erased log changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OldCallLogReport {
    Recorded,
    /// The meeting has no listed log: not imported, not at the media step, or reported before.
    NotListed,
}

/// Whether a meeting's purge waits for its old call log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OldCallLog {
    /// No log, or the desktop reported it gone.
    Gone,
    Listed,
}

impl Store {
    /// The logs whose meeting's content is erased and whose delete the desktop has not reported,
    /// oldest import first.
    ///
    /// # Errors
    ///
    /// The database error.
    pub async fn old_call_log_erases(&self) -> Result<Vec<OldCallLogErase>> {
        let rows = sqlx::query!(
            "SELECT l.meeting_id, l.input_file FROM legacy_mc_meetings l
             JOIN meeting_deletions d ON d.meeting_id = l.meeting_id
             WHERE d.state = $1 AND l.input_erased_at IS NULL
             ORDER BY l.imported_at, l.meeting_id",
            MeetingErasure::CONTENT_ERASED,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| OldCallLogErase {
                meeting: MeetingId::from_uuid(row.meeting_id),
                input_file: row.input_file,
            })
            .collect())
    }

    /// Records that the desktop deleted the listed log of `meeting`, with its transition. A
    /// report for a log that is not listed changes nothing.
    ///
    /// # Errors
    ///
    /// The database error.
    pub async fn confirm_old_call_log_erased(
        &self,
        meeting: MeetingId,
    ) -> Result<OldCallLogReport> {
        let mut transaction = self.pool.begin().await?;
        let Some(current @ MeetingErasure::ContentErased) =
            locked_erasure(&mut transaction, meeting).await?
        else {
            return Ok(OldCallLogReport::NotListed);
        };
        match old_call_log_of(&mut transaction, meeting).await? {
            OldCallLog::Gone => return Ok(OldCallLogReport::NotListed),
            OldCallLog::Listed => {}
        }
        let now = clock::now(&mut transaction).await?;
        let event = MeetingErasureEvent::OldCallLogErased;
        let next = erasure::step(current, event, now).map_err(refused)?;
        sqlx::query!(
            "UPDATE legacy_mc_meetings SET input_erased_at = now() WHERE meeting_id = $1",
            meeting.as_uuid(),
        )
        .execute(&mut *transaction)
        .await?;
        record_transition(&mut transaction, meeting, (current, next), event).await?;
        transaction.commit().await?;
        Ok(OldCallLogReport::Recorded)
    }
}

/// Whether `meeting` still has a log for the desktop to delete.
pub(super) async fn old_call_log_of(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<OldCallLog> {
    let is_listed = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM legacy_mc_meetings
                          WHERE meeting_id = $1 AND input_erased_at IS NULL) AS "is_listed!""#,
        meeting.as_uuid(),
    )
    .fetch_one(connection)
    .await?;
    Ok(if is_listed {
        OldCallLog::Listed
    } else {
        OldCallLog::Gone
    })
}
