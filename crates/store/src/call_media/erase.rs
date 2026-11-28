//! The erase of a purged meeting's media (decisions 87 and 93). The meeting purge asks for it,
//! the purge-due poll lists the record for the desktop, and the desktop's `media_erased` line
//! reports every copy gone.

use jiff::Timestamp;
use lifefs_core::call_media::{CallMediaError, CallMediaRejection, step};
use lifefs_core::{CallId, CallKey, CallMedia, CallMediaEvent, CaptureEnd, DriveFileId};
use sqlx::PgConnection;

use super::lines::record_of_line;
use super::{CallMediaRecord, MediaLineChange, record_transition};
use crate::{Result, Store, clock};

/// How far the erase of a call's media is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaErase {
    /// The call has no media record, so there is nothing to erase.
    NoRecord,
    /// The record is `EraseDue`: the desktop has not reported the erase.
    Pending,
    /// The desktop reported every copy gone.
    Erased,
}

impl Store {
    /// Moves the call's record to `EraseDue`, from any state but the erase's own, and says how
    /// far the erase is. Safe to call on every sweep: an `EraseDue` record stays as it is. The
    /// purge columns go with the move; the transitions keep their history.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn request_media_erase(&self, call: CallId) -> Result<MediaErase> {
        let mut transaction = self.pool.begin().await?;
        let current = sqlx::query_scalar!(
            "SELECT state FROM call_media WHERE call_id = $1 FOR UPDATE",
            call.as_uuid(),
        )
        .fetch_optional(&mut *transaction)
        .await?
        .map(|state| state.parse::<CallMedia>())
        .transpose()?;
        let progress = match current {
            None => MediaErase::NoRecord,
            Some(CallMedia::EraseDue) => MediaErase::Pending,
            Some(CallMedia::Erased) => MediaErase::Erased,
            Some(
                current @ (CallMedia::Stems
                | CallMedia::Finalizing
                | CallMedia::Finalized
                | CallMedia::FinalizeFailed
                | CallMedia::Archived
                | CallMedia::PurgeDue
                | CallMedia::PurgeKept
                | CallMedia::Purged
                | CallMedia::VideoPurgeDue
                | CallMedia::VideoPurgeKept
                | CallMedia::VideoPurged
                | CallMedia::VideoPurgeWithdrawn),
            ) => {
                let next = step(&current, &CallMediaEvent::EraseRequested)?;
                sqlx::query!(
                    "UPDATE call_media
                     SET state = $2, erase_requested_at = now(), purge_marked_at = NULL,
                         purged_at = NULL, purge_kept_reason = NULL, purge_kept_at = NULL
                     WHERE call_id = $1",
                    call.as_uuid(),
                    <&'static str>::from(next),
                )
                .execute(&mut *transaction)
                .await?;
                record_transition(
                    &mut transaction,
                    call,
                    current,
                    CallMediaEvent::EraseRequested,
                    next,
                )
                .await?;
                MediaErase::Pending
            }
        };
        transaction.commit().await?;
        Ok(progress)
    }

    /// The records whose erase the desktop has not reported, oldest capture first.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn media_erase_due(&self) -> Result<Vec<CallMediaRecord>> {
        self.records_in(&[CallMedia::EraseDue]).await
    }
}

/// Moves a record just written to `EraseDue` when its meeting's purge has erased the content
/// already: that purge found no record, took the media as absent, and will not ask again. Gives
/// the record's state after the call.
pub(super) async fn erase_for_purged_meeting_in(
    connection: &mut PgConnection,
    call: CallId,
    current: CallMedia,
) -> Result<CallMedia> {
    let is_meeting_purged = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM meetings m JOIN meeting_deletions d ON d.meeting_id = m.id
             WHERE m.stream_key = $1::uuid::text AND d.state <> 'hidden'
           ) AS "is_purged!""#,
        call.as_uuid(),
    )
    .fetch_one(&mut *connection)
    .await?;
    if !is_meeting_purged {
        return Ok(current);
    }
    let next = step(&current, &CallMediaEvent::EraseRequested)?;
    sqlx::query!(
        "UPDATE call_media SET state = $2, erase_requested_at = now() WHERE call_id = $1",
        call.as_uuid(),
        <&'static str>::from(next),
    )
    .execute(&mut *connection)
    .await?;
    record_transition(
        connection,
        call,
        current,
        CallMediaEvent::EraseRequested,
        next,
    )
    .await?;
    Ok(next)
}

/// Stores the Drive folder of an archive line that `step` refused because the erase was asked
/// first, so the erase order names the Drive copy too. A record in any other state, or one that
/// names a Drive folder already, is left as it is.
pub(super) async fn note_drive_copy_in(
    connection: &mut PgConnection,
    call: CallId,
    current: CallMedia,
    drive_folder_id: &DriveFileId,
    drive_account: Option<&str>,
) -> Result<()> {
    match current {
        CallMedia::EraseDue => {
            sqlx::query!(
                "UPDATE call_media SET drive_folder_id = $2, drive_account = $3
                 WHERE call_id = $1 AND drive_folder_id IS NULL",
                call.as_uuid(),
                drive_folder_id.as_str(),
                drive_account,
            )
            .execute(&mut *connection)
            .await?;
        }
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurged
        | CallMedia::VideoPurgeWithdrawn
        | CallMedia::FinalizeFailed
        | CallMedia::Erased => {}
    }
    Ok(())
}

/// `EraseDue` to `Erased`: the desktop removed the call folder and the Drive folder. A resend on
/// an `Erased` record changes nothing; a line for a record with no erase asked is refused.
pub(super) async fn erased_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    reported_at: Timestamp,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match step(&current, &CallMediaEvent::Erased) {
        Ok(next) => next,
        Err(CallMediaError {
            reason: CallMediaRejection::AlreadyErased,
            ..
        }) => return Ok(MediaLineChange::NotDue),
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    sqlx::query!(
        "UPDATE call_media SET state = $2, erased_at = $3 WHERE call_id = $1",
        call.as_uuid(),
        <&'static str>::from(next),
        clock::to_db(reported_at, "reported_at")?,
    )
    .execute(&mut *connection)
    .await?;
    record_transition(connection, call, current, CallMediaEvent::Erased, next).await?;
    Ok(MediaLineChange::EraseReported)
}
