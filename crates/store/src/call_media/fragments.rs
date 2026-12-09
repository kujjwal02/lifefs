//! The desktop's reports about a call's video fragments (decision 128): a release pass that kept
//! them, one that gave up, or one that released them. The fragment lifecycle lives in the call
//! folder. `call_media_fragment_reports` keeps every report; the record shows the newest, by the
//! Mac's clock, so the meeting page and the Settings list of kept calls show a kept release as
//! they show a refused purge.

use jiff::Timestamp;
use lifefs_core::{CallKey, CaptureEnd, FragmentsKept, FragmentsReport};
use sqlx::PgConnection;

use super::lines::record_of_line;
use super::{CallMediaRecord, MediaLineChange, RecordRow, read_record};
use crate::{Error, Result, Store, clock};

/// `call_media_fragment_reports.release` as stored.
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
                field: "call_media_fragment_reports.release",
            })
    }
}

/// Adds `report` to the report history of the record of `key` and `at`. A resend of a stored
/// report adds no row. A late report of an older pass joins the history and changes nothing the
/// record shows. No `CallMedia` state moves: the fragments have their own lifecycle, and the
/// media files stay where they are.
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
    // The outer SELECT reads the snapshot before the INSERT, so it compares the new report with
    // the earlier ones only.
    let is_newest = sqlx::query_scalar!(
        r#"WITH added AS (
             INSERT INTO call_media_fragment_reports (call_id, release, kept_reason, reported_at)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (call_id, reported_at) DO NOTHING
             RETURNING call_id
           )
           SELECT NOT EXISTS (
             SELECT 1 FROM call_media_fragment_reports earlier
             WHERE earlier.call_id = $1 AND earlier.reported_at > $4
           ) AS "is_newest!"
           FROM added"#,
        call.as_uuid(),
        release.as_str(),
        reason.map(<&'static str>::from),
        clock::to_db(reported_at, "reported_at")?,
    )
    .fetch_optional(&mut *connection)
    .await?;
    match is_newest {
        Some(true) => Ok(MediaLineChange::FragmentsReported(report)),
        Some(false) | None => Ok(MediaLineChange::NotDue),
    }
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
            r#"SELECT m.call_id, m.call_key, m.media_at, m.state, m.manifest, m.drive_folder_id,
                    m.drive_account, m.call_folder,
                    m.finalized_at, m.archived_at, m.purge_marked_at, m.purge_kept_reason,
                    m.purge_kept_at, m.purged_at, m.restored_at, m.erase_requested_at, m.erased_at,
                    newest.release AS "fragments_release?",
                    newest.kept_reason AS "fragments_kept_reason?",
                    newest.reported_at AS "fragments_reported_at?"
             FROM call_media m
             LEFT JOIN LATERAL (
               SELECT release, kept_reason, reported_at FROM call_media_fragment_reports report
               WHERE report.call_id = m.call_id ORDER BY report.reported_at DESC LIMIT 1
             ) newest ON true
             WHERE newest.release IN ('kept', 'gave_up') ORDER BY m.media_at"#,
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
