//! The desktop's reports about the files on the Mac: deleted after the purge mark, kept with a
//! reason (decision 79), or restored from Drive. Every report carries its time by the Mac's
//! clock, and the store compares report times only with other report times, so a skew between
//! the Mac's and the server's clocks cannot order a restore against a delete wrongly.

use jiff::Timestamp;
use lifefs_core::call_media::step;
use lifefs_core::{CallKey, CallMedia, CallMediaEvent, CaptureEnd, PurgeKept};
use sqlx::PgConnection;

use super::lines::record_of_line;
use super::{MediaLineChange, record_transition};
use crate::{Result, clock};

/// What `step` says of a delete or keep report: the next state, or the change to report. Only a
/// record due for a purge (`PurgeDue`, `PurgeKept`, or their video purge states) takes one: the
/// mark is where `media.purge_enabled` and the retention are checked, so a report on any other
/// record is refused and the record stays. A report that arrived before the mark stays refused:
/// the desktop sends it again after the mark. A resend of the delete report on a `Purged` or
/// `VideoPurged` record is no change. A `VideoPurgeWithdrawn` record takes a late delete of the
/// mark a pass held when the switch went off.
fn reported(
    current: CallMedia,
    event: CallMediaEvent,
) -> std::result::Result<CallMedia, MediaLineChange> {
    match step(&current, &event) {
        Ok(next) => Ok(next),
        Err(refusal) => Err(match current {
            CallMedia::Purged | CallMedia::VideoPurged => MediaLineChange::NotDue,
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::VideoPurgeWithdrawn
            | CallMedia::Archived
            | CallMedia::FinalizeFailed => MediaLineChange::DeleteNotDue(current),
            CallMedia::PurgeDue
            | CallMedia::PurgeKept
            | CallMedia::VideoPurgeDue
            | CallMedia::VideoPurgeKept
            | CallMedia::EraseDue
            | CallMedia::Erased => MediaLineChange::Refused(refusal),
        }),
    }
}

/// `PurgeDue` or `PurgeKept` to `Purged`: the desktop deleted the files of a record the purge
/// job marked. A video purge's delete moves its record to `VideoPurged`, also from the
/// `VideoPurgeWithdrawn` a withdrawal left while the desktop deleted. `reported_at` is the
/// delete's time by the Mac's clock; a line written before the desktop sent it is stored at the
/// server's time. A report no newer than the last restore was
/// about an earlier mark, so it changes nothing; nor does a line with no time on a record that
/// was ever restored, since its order against the restore is unknown.
pub(super) async fn confirm_purge_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    reported_at: Option<Timestamp>,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match reported(current, CallMediaEvent::LocalFilesDeleted) {
        Ok(next) => next,
        Err(change) => return Ok(change),
    };
    let reported_at = reported_at
        .map(|at| clock::to_db(at, "reported_at"))
        .transpose()?;
    let deleted = sqlx::query!(
        "UPDATE call_media
         SET state = $2, purged_at = COALESCE($3, now()), purge_kept_reason = NULL,
             purge_kept_at = NULL
         WHERE call_id = $1
           AND (restored_at IS NULL OR restored_at < $3::timestamptz)",
        call.as_uuid(),
        <&'static str>::from(next),
        reported_at,
    )
    .execute(&mut *connection)
    .await?;
    if deleted.rows_affected() == 0 {
        return Ok(MediaLineChange::NotDue);
    }
    record_transition(
        connection,
        call,
        current,
        CallMediaEvent::LocalFilesDeleted,
        next,
    )
    .await?;
    Ok(MediaLineChange::DeleteReported(next))
}

/// `PurgeDue` or `PurgeKept` to `PurgeKept`: why the desktop kept the files of a marked record.
/// The newest report by `reported_at` wins, so a late resend of an older pass changes nothing. A
/// report no newer than the last restore was about an earlier mark, so it changes nothing
/// either.
pub(super) async fn keep_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    reported_at: Timestamp,
    reason: PurgeKept,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match reported(current, CallMediaEvent::PurgeKept) {
        Ok(next) => next,
        Err(change) => return Ok(change),
    };
    let kept = sqlx::query!(
        "UPDATE call_media SET state = $2, purge_kept_reason = $3, purge_kept_at = $4
         WHERE call_id = $1
           AND (purge_kept_at IS NULL OR purge_kept_at < $4)
           AND (restored_at IS NULL OR restored_at < $4)",
        call.as_uuid(),
        <&'static str>::from(next),
        <&'static str>::from(reason),
        clock::to_db(reported_at, "reported_at")?,
    )
    .execute(&mut *connection)
    .await?;
    if kept.rows_affected() == 0 {
        return Ok(MediaLineChange::NotDue);
    }
    record_transition(connection, call, current, CallMediaEvent::PurgeKept, next).await?;
    Ok(MediaLineChange::KeptReported(reason))
}

/// `Archived`, `PurgeDue`, `PurgeKept` or `Purged` to `Archived` with the `Restored` event: the
/// files are back in the call folder beside the Drive copy. The purge mark, the delete report
/// and a keep reason go, and the retention counts again from `reported_at`. A report no newer
/// than the stored restore, keep report or delete report changes nothing, so a late resend
/// never undoes a later purge. All three times are the Mac's.
pub(super) async fn restore_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    reported_at: Timestamp,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match step(&current, &CallMediaEvent::Restored) {
        Ok(next) => next,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    let restored = sqlx::query!(
        "UPDATE call_media
         SET state = $2, restored_at = $3, purge_marked_at = NULL, purged_at = NULL,
             purge_kept_reason = NULL, purge_kept_at = NULL
         WHERE call_id = $1 AND (restored_at IS NULL OR restored_at < $3)
           AND (purged_at IS NULL OR purged_at < $3)
           AND (purge_kept_at IS NULL OR purge_kept_at < $3)",
        call.as_uuid(),
        <&'static str>::from(next),
        clock::to_db(reported_at, "reported_at")?,
    )
    .execute(&mut *connection)
    .await?;
    if restored.rows_affected() == 0 {
        return Ok(MediaLineChange::NotDue);
    }
    record_transition(connection, call, current, CallMediaEvent::Restored, next).await?;
    Ok(MediaLineChange::Moved(next))
}
