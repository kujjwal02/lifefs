//! Media lines applied again after their first arrival changed nothing: the call or the record
//! did not exist yet, or the record was not in the state the line needs. The replay also
//! rebuilds a lost record, up to `Archived`. The purge mark lives only in `call_media`, so a
//! rebuilt record that was `Purged` comes back `Archived`. The next sweep marks it again, and the
//! desktop's next purge pass sends the `media_purged` line again.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallMedia, ClosedSet as _, ObservationId, SourceKind};

use super::MediaLineChange;
use super::lines::apply_media_line;
use crate::call_audio::read_body;
use crate::{Error, Result, Store, calls};

/// The external id parts of the lines a replay applies, as `CallAudioLine::external_id` writes
/// them. A `media_purged` line is applied only when it arrives: one that came before the purge
/// mark must not report a delete the desktop has not done since. The desktop sends it again
/// after the mark, and intake applies the resend.
const REPLAYED_LINE_PATTERNS: [&str; 2] = ["%:media\\_finalized:-:%", "%:media\\_archived:-:%"];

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
    /// Applies every stored `media_finalized` and `media_archived` line that its record has not
    /// taken, in capture order and finalize before archive within one capture. The external id
    /// is rebuilt from `media_at` truncated to the millisecond, as `CallAudioLine::external_id`
    /// writes it. Postgres keeps microseconds, so the two agree for every capture time after
    /// 2000. The query leaves out lines their record took already, so a run over a settled store
    /// decodes and writes nothing. The apply runs under the call book lock; a line that intake applied between the
    /// query and the lock is refused by `step` and counts as waiting.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn replay_media_lines(&self) -> Result<MediaReplay> {
        let rows = sqlx::query!(
            "WITH taken AS (
                 SELECT call_key || ':media_finalized:-:'
                        || trunc(extract(epoch FROM media_at) * 1000)::bigint AS external_id
                 FROM call_media
                 UNION ALL
                 SELECT call_key || ':media_archived:-:'
                        || trunc(extract(epoch FROM media_at) * 1000)::bigint
                 FROM call_media WHERE state <> $3
             )
             SELECT o.id, o.raw FROM observations o
             WHERE o.source_id = $1 AND o.external_id LIKE ANY ($2)
               AND NOT EXISTS (SELECT 1 FROM taken WHERE taken.external_id = o.external_id)",
            SourceKind::CallAudio.as_str(),
            &REPLAYED_LINE_PATTERNS.map(str::to_owned),
            <&'static str>::from(CallMedia::Finalized),
        )
        .fetch_all(&self.pool)
        .await?;
        let mut replay = MediaReplay::default();
        let mut lines = Vec::with_capacity(rows.len());
        for row in rows {
            match read_body(&row.raw) {
                Ok(line) => lines.push(line),
                Err(Error::Corrupt { .. }) => {
                    replay.unreadable.push(ObservationId::from_uuid(row.id));
                }
                Err(error) => return Err(error),
            }
        }
        if lines.is_empty() {
            return Ok(replay);
        }
        lines.sort_by_key(capture_order);
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        for line in &lines {
            match apply_media_line(&mut transaction, line).await? {
                MediaLineChange::Moved(_) => replay.applied += 1,
                // A finalize or archive line never reports a delete; the arm keeps the match
                // closed.
                MediaLineChange::DeleteReported
                | MediaLineChange::NotDue
                | MediaLineChange::NoCall
                | MediaLineChange::NoRecord
                | MediaLineChange::BadDriveFolderId
                | MediaLineChange::DeleteNotDue(_)
                | MediaLineChange::Refused(_) => replay.waiting += 1,
            }
        }
        transaction.commit().await?;
        Ok(replay)
    }
}

fn media_line_capture(line: &CallAudioLine) -> Option<(&str, Timestamp)> {
    match line {
        CallAudioLine::MediaFinalized { call_key, at, .. }
        | CallAudioLine::MediaArchived { call_key, at, .. }
        | CallAudioLine::MediaPurged { call_key, at } => Some((call_key.as_str(), *at)),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::Diarization { .. } => None,
    }
}

/// Capture time first, then the order the desktop writes the lines of one capture.
fn capture_order(line: &CallAudioLine) -> (Option<Timestamp>, u8) {
    let rank = match line {
        CallAudioLine::MediaFinalized { .. } => 0,
        CallAudioLine::MediaArchived { .. } => 1,
        // The query selects no `media_purged` line, nor any line of the other kinds.
        CallAudioLine::MediaPurged { .. }
        | CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::Diarization { .. } => 2,
    };
    (media_line_capture(line).map(|(_, at)| at), rank)
}
