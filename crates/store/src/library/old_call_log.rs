//! The raw call log of a meeting imported from the old meeting-capture app (decision 96). The
//! importer stores the log's path under that app's data folder, `browser-calls/<stem>.jsonl` or
//! `huddles/<stem>.jsonl`. The meeting purge lists the log for the desktop once the content is
//! erased, and the meeting is not purged until the desktop reports the file gone. A
//! transcriptonic payload is no call log, so only the Meet and huddle kinds are listed.

use lifefs_core::MeetingId;
use sqlx::{PgConnection, Row as _};

use super::erasure::MeetingErasure;
use crate::{Result, Store};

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
        let rows = sqlx::query(
            "SELECT l.meeting_id, l.input_file FROM legacy_mc_meetings l
             JOIN meeting_deletions d ON d.meeting_id = l.meeting_id
             WHERE d.state = $1 AND l.input_erased_at IS NULL AND l.input_kind IN ('browser-call-log', 'slack-huddle-log')
             ORDER BY l.imported_at, l.meeting_id",
        )
        .bind(MeetingErasure::CONTENT_ERASED)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(OldCallLogErase {
                    meeting: MeetingId::from_uuid(row.try_get("meeting_id")?),
                    input_file: row.try_get("input_file")?,
                })
            })
            .collect()
    }

    /// Records that the desktop deleted the listed log of `meeting`. A report for a log that is
    /// not listed changes nothing.
    ///
    /// # Errors
    ///
    /// The database error.
    pub async fn confirm_old_call_log_erased(
        &self,
        meeting: MeetingId,
    ) -> Result<OldCallLogReport> {
        let updated = sqlx::query(
            "UPDATE legacy_mc_meetings l SET input_erased_at = now()
             FROM meeting_deletions d
             WHERE l.meeting_id = $1 AND d.meeting_id = l.meeting_id AND d.state = $2
               AND l.input_erased_at IS NULL AND l.input_kind IN ('browser-call-log', 'slack-huddle-log')",
        )
        .bind(meeting.as_uuid())
        .bind(MeetingErasure::CONTENT_ERASED)
        .execute(&self.pool)
        .await?;
        Ok(if updated.rows_affected() == 0 {
            OldCallLogReport::NotListed
        } else {
            OldCallLogReport::Recorded
        })
    }
}

/// Whether `meeting` still has a log for the desktop to delete.
pub(super) async fn old_call_log_of(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<OldCallLog> {
    let is_listed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM legacy_mc_meetings
                        WHERE meeting_id = $1 AND input_erased_at IS NULL
                          AND input_kind IN ('browser-call-log', 'slack-huddle-log'))",
    )
    .bind(meeting.as_uuid())
    .fetch_one(connection)
    .await?;
    Ok(if is_listed {
        OldCallLog::Listed
    } else {
        OldCallLog::Gone
    })
}
