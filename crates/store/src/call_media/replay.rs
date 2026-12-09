//! Media lines applied again after their first arrival changed nothing: the call or the record
//! did not exist yet, or the record was not in the state the line needs. The replay also
//! rebuilds a lost record, up to `Archived` with its newest restore, and `lifefs media replay`
//! runs it on demand. The purge mark lives only in `call_media`, so a rebuilt record that was
//! `PurgeDue`, `PurgeKept` or `Purged` comes back `Archived`. The next purge-due poll marks it
//! again, and the desktop's next purge pass sends the `media_purged` line again. A rebuilt record
//! of a purged meeting moves to `EraseDue` as its finalize line applies, and a stored
//! `media_erased` line then moves it to `Erased`: an erase report is final, so replaying it can
//! undo nothing.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallMedia, ObservationId};
use uuid::Uuid;

use super::MediaLineChange;
use super::lines::apply_media_line;
use crate::call_audio::read_body;
use crate::{Error, Result, Store, calls};

/// What one replay did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaReplay {
    /// Lines that moved a record.
    pub applied: usize,
    /// Lines that still change nothing: no call owns them yet, or the record refuses them.
    pub waiting: usize,
    /// Stored bodies that are no call-audio line. The replay skips them, so one bad row does not
    /// stop the rest.
    pub unreadable: Vec<ObservationId>,
}

impl Store {
    /// Applies every stored `media_finalize_failed`, `media_finalized`, `media_archived` and
    /// `media_restored` line that its record has not taken, in capture order, and within one
    /// capture in the order the desktop writes them. A restore applies only when it is newer
    /// than the record's restore and reported delete. A `media_purged` or `media_purge_kept`
    /// line is applied only when it arrives: one that came before the purge mark must not report
    /// a delete the desktop has not done since. The desktop sends it again, and intake applies
    /// the resend.
    ///
    /// The query reads the replayed kinds through the partial index
    /// `observations_replayed_media_lines`, whose predicate is the literal filter below, so a
    /// sweep never reads the other call-audio lines. The external id is rebuilt from `media_at`
    /// truncated to the millisecond, as `CallAudioLine::external_id` writes it. Postgres keeps
    /// microseconds, so the two agree for every capture time after 2000. A time in a body is cut
    /// to microseconds before the cast, as sqlx cuts a bound time; the cast alone would round it.
    /// The query leaves out lines their record took already, restores no newer than the
    /// record's last report, restores of a record being erased, and archive lines whose Drive
    /// folder id intake refuses for good. A line that still waits is one whose call
    /// or record does not exist, or a finalize line of a second capture of a call.
    /// The apply runs under the call book lock; a line that intake applied between the query and
    /// the lock is refused by `step` and counts as waiting.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn replay_media_lines(&self) -> Result<MediaReplay> {
        let rows = sqlx::query!(
            "WITH taken AS (
                 SELECT call_key || ':media_finalize_failed:-:'
                        || trunc(extract(epoch FROM media_at) * 1000)::bigint AS external_id
                 FROM call_media
                 UNION ALL
                 SELECT call_key || ':media_finalized:-:'
                        || trunc(extract(epoch FROM media_at) * 1000)::bigint
                 FROM call_media WHERE state <> $1
                 UNION ALL
                 SELECT call_key || ':media_archived:-:'
                        || trunc(extract(epoch FROM media_at) * 1000)::bigint
                 FROM call_media WHERE state NOT IN ($1, $2, $5)
             )
             SELECT o.id, o.raw FROM observations o
             WHERE o.source_id = 'call-audio'
               AND o.body ->> 'type' IN
                   ('media_finalize_failed', 'media_finalized', 'media_archived',
                    'media_restored', 'media_erased')
               AND NOT EXISTS (SELECT 1 FROM taken WHERE taken.external_id = o.external_id)
               AND NOT (o.body ->> 'type' = 'media_archived'
                        AND o.body ->> 'drive_folder_id' !~ '^[A-Za-z0-9_-]+$')
               AND NOT (o.body ->> 'type' = 'media_restored' AND EXISTS (
                   SELECT 1 FROM call_media cm
                   WHERE cm.call_key = o.body ->> 'call_key'
                     AND cm.media_at = regexp_replace(o.body ->> 'at', '(\\.\\d{6})\\d+', '\\1')
                                       ::timestamptz
                     AND (cm.state IN ($3, $4)
                          OR GREATEST(cm.restored_at, cm.purged_at, cm.purge_kept_at)
                             >= regexp_replace(o.body ->> 'reported_at', '(\\.\\d{6})\\d+',
                                               '\\1')::timestamptz)))
               AND NOT (o.body ->> 'type' = 'media_erased' AND EXISTS (
                   SELECT 1 FROM call_media cm
                   WHERE cm.call_key = o.body ->> 'call_key' AND cm.state = $4
                     AND cm.media_at = regexp_replace(o.body ->> 'at', '(\\.\\d{6})\\d+', '\\1')
                                       ::timestamptz))",
            <&'static str>::from(CallMedia::FinalizeFailed),
            <&'static str>::from(CallMedia::Finalized),
            <&'static str>::from(CallMedia::EraseDue),
            <&'static str>::from(CallMedia::Erased),
            <&'static str>::from(CallMedia::VideoPurgeWithdrawn),
        )
        .fetch_all(&self.pool)
        .await?;
        let mut replay = MediaReplay::default();
        let mut lines = decoded(rows.into_iter().map(|row| (row.id, row.raw)), &mut replay)?;
        if lines.is_empty() {
            return Ok(replay);
        }
        lines.sort_by_key(capture_order);
        self.apply_in_order(&lines, &mut replay).await?;
        Ok(replay)
    }

    /// Applies `lines` in their order under the call book lock, and counts each.
    async fn apply_in_order(
        &self,
        lines: &[CallAudioLine],
        replay: &mut MediaReplay,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        for line in lines {
            match apply_media_line(&mut transaction, line).await? {
                MediaLineChange::Moved(_) | MediaLineChange::EraseReported => replay.applied += 1,
                // The replay applies no delete, keep or fragment report; the arm keeps the match closed.
                MediaLineChange::DeleteReported(_)
                | MediaLineChange::KeptReported(_)
                | MediaLineChange::FragmentsReported(_)
                | MediaLineChange::NotDue
                | MediaLineChange::NoCall
                | MediaLineChange::NoRecord
                | MediaLineChange::BadDriveFolderId
                | MediaLineChange::DeleteNotDue(_)
                | MediaLineChange::Refused(_) => replay.waiting += 1,
            }
        }
        transaction.commit().await?;
        Ok(())
    }
}

/// The stored bodies as lines. A body that is no call-audio line goes to `replay.unreadable`.
fn decoded(
    rows: impl Iterator<Item = (Uuid, Vec<u8>)>,
    replay: &mut MediaReplay,
) -> Result<Vec<CallAudioLine>> {
    let mut lines = Vec::new();
    for (id, raw) in rows {
        match read_body(&raw) {
            Ok(line) => lines.push(line),
            Err(Error::Corrupt { .. } | Error::UnknownLineType(_)) => {
                replay.unreadable.push(ObservationId::from_uuid(id));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(lines)
}

/// Capture time first, then the order the desktop writes the lines of one capture: a failed
/// finalize before a later finalize that worked, then the archive, then restores.
fn capture_order(line: &CallAudioLine) -> (Option<Timestamp>, u8) {
    match line {
        CallAudioLine::MediaFinalizeFailed { at, .. } => (Some(at.timestamp()), 0),
        CallAudioLine::MediaFinalized { at, .. } => (Some(at.timestamp()), 1),
        CallAudioLine::MediaArchived { at, .. } => (Some(at.timestamp()), 2),
        // After the archive. The store keeps the newest restore, so restores need no order.
        CallAudioLine::MediaRestored { at, .. } => (Some(at.timestamp()), 3),
        // Last: the erase report needs the record the earlier lines rebuilt.
        CallAudioLine::MediaErased { at, .. } => (Some(at.timestamp()), 4),
        // The query selects none of these kinds.
        CallAudioLine::MediaPurged { at, .. }
        | CallAudioLine::MediaPurgeKept { at, .. }
        | CallAudioLine::MediaFragments { at, .. } => (Some(at.timestamp()), 5),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::Diarization { .. } => (None, 3),
    }
}
