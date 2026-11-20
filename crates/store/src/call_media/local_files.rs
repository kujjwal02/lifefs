//! The desktop's reports about the files on the Mac: deleted after the purge mark, kept with a
//! reason (decision 79), or restored from Drive.

use jiff::Timestamp;
use lifefs_core::call_media::step;
use lifefs_core::{CallKey, CallMedia, CallMediaEvent, CaptureEnd, PurgeKept};
use sqlx::PgConnection;

use super::lines::record_of_line;
use super::{MediaLineChange, record_transition};
use crate::{Result, clock};

/// Only a `Purged` record takes a delete or keep report: the mark is where
/// `media.purge_enabled` and the retention are checked, so a report on any other record is
/// refused and the record stays. A report that arrived before the mark stays refused: the
/// desktop sends it again after the mark.
fn due_for_report(current: CallMedia) -> std::result::Result<(), MediaLineChange> {
    match current {
        CallMedia::Purged => Ok(()),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::FinalizeFailed => Err(MediaLineChange::DeleteNotDue(current)),
    }
}

/// Records that the desktop deleted the files of a record the purge job marked, and clears a
/// keep reason an earlier pass left.
pub(super) async fn confirm_purge_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    if let Err(change) = due_for_report(current) {
        return Ok(change);
    }
    let reported = sqlx::query!(
        "UPDATE call_media
         SET purged_at = now(), purge_kept_reason = NULL, purge_kept_at = NULL
         WHERE call_id = $1 AND purged_at IS NULL",
        call.as_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(if reported.rows_affected() == 0 {
        MediaLineChange::NotDue
    } else {
        MediaLineChange::DeleteReported
    })
}

/// Records why the desktop kept the files of a marked record. The newest report by
/// `reported_at` wins, so a late resend of an older pass changes nothing. A report no newer than
/// the last restore was about an earlier mark, so it changes nothing either. A record whose
/// delete is reported takes none.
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
    if let Err(change) = due_for_report(current) {
        return Ok(change);
    }
    let reported = sqlx::query!(
        "UPDATE call_media SET purge_kept_reason = $2, purge_kept_at = $3
         WHERE call_id = $1 AND purged_at IS NULL
           AND (purge_kept_at IS NULL OR purge_kept_at < $3)
           AND (restored_at IS NULL OR restored_at < $3)",
        call.as_uuid(),
        <&'static str>::from(reason),
        clock::to_db(reported_at, "reported_at")?,
    )
    .execute(connection)
    .await?;
    Ok(if reported.rows_affected() == 0 {
        MediaLineChange::NotDue
    } else {
        MediaLineChange::KeptReported(reason)
    })
}

/// `Purged -> Archived` or `Archived -> Archived` with the `Restored` event: the files are back
/// in the call folder beside the Drive copy. The purge mark, the delete report and a keep reason
/// go, and the retention counts again from `reported_at`. A report no newer than the stored
/// restore or the reported delete changes nothing, so a late resend never undoes a later purge.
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
           AND (purged_at IS NULL OR purged_at < $3)",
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
