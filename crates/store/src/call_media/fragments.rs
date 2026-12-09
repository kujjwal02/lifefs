//! The desktop's reports about a call's video fragments (decision 128): a release pass that kept
//! them, one that gave up, or one that released them. The fragment lifecycle lives in the call
//! folder; the record keeps only the newest report, by the Mac's clock, so the meeting page and
//! the Settings list of kept calls show a kept release as they show a refused purge.

use jiff::Timestamp;
use lifefs_core::{CallKey, CaptureEnd, FragmentsKept, FragmentsReport};
use sqlx::PgConnection;

use super::lines::record_of_line;
use super::{CallMediaRecord, MediaLineChange, RecordRow, read_record};
use crate::{Error, Result, Store, clock};

/// `call_media.fragments_release` as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StoredRelease {
    Kept,
    GaveUp,
    Released,
}

impl StoredRelease {
    const fn of(report: FragmentsReport) -> (Self, Option<FragmentsKept>) {
        match report {
            FragmentsReport::Kept { reason } => (Self::Kept, Some(reason)),
            FragmentsReport::GaveUp { reason } => (Self::GaveUp, Some(reason)),
            FragmentsReport::Released => (Self::Released, None),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::GaveUp => "gave_up",
            Self::Released => "released",
        }
    }

    pub(super) fn parse(stored: &str) -> Result<Self> {
        [Self::Kept, Self::GaveUp, Self::Released]
            .into_iter()
            .find(|release| release.as_str() == stored)
            .ok_or(Error::Corrupt {
                field: "call_media.fragments_release",
            })
    }
}

/// Stores `report` on the record of `key` and `at` when it is newer than the stored one. A late
/// resend of an older pass changes nothing. No `CallMedia` state moves: the fragments have their
/// own lifecycle, and the media files stay where they are.
pub(super) async fn report_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    reported_at: Timestamp,
    report: FragmentsReport,
) -> Result<MediaLineChange> {
    let Some((call, _state)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let (release, reason) = StoredRelease::of(report);
    let stored = sqlx::query!(
        "UPDATE call_media
         SET fragments_release = $2, fragments_kept_reason = $3, fragments_reported_at = $4
         WHERE call_id = $1
           AND (fragments_reported_at IS NULL OR fragments_reported_at < $4)",
        call.as_uuid(),
        release.as_str(),
        reason.map(<&'static str>::from),
        clock::to_db(reported_at, "reported_at")?,
    )
    .execute(&mut *connection)
    .await?;
    if stored.rows_affected() == 0 {
        return Ok(MediaLineChange::NotDue);
    }
    Ok(MediaLineChange::FragmentsReported(report))
}

impl Store {
    /// The records whose last fragment release kept or gave up on the video fragments, and whose
    /// report still stands, oldest capture first: the Settings list of kept calls shows them
    /// beside the refused purges (decision 128).
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`], [`crate::Error::Corrupt`] or [`crate::Error::Database`].
    pub async fn media_fragments_kept(&self) -> Result<Vec<CallMediaRecord>> {
        let rows = sqlx::query_as!(
            RecordRow,
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, drive_account,
                    call_folder,
                    finalized_at, archived_at, purge_marked_at, purge_kept_reason, purge_kept_at,
                    purged_at, restored_at, erase_requested_at, erased_at,
                    fragments_release, fragments_kept_reason, fragments_reported_at
             FROM call_media WHERE fragments_release IN ('kept', 'gave_up') ORDER BY media_at",
        )
        .fetch_all(&self.pool)
        .await?;
        let records = rows
            .into_iter()
            .map(read_record)
            .collect::<Result<Vec<_>>>()?;
        Ok(records
            .into_iter()
            .filter(|record| record.kept_fragments != super::KeptFragments::NoneKept)
            .collect())
    }
}
