//! Media lines applied again after their first arrival changed nothing: the call or the record
//! did not exist yet, or the record was not in the state the line needs. The record is derived
//! from the lines, so the replay also rebuilds a record that is lost.

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallMedia, ClosedSet as _, SourceKind};
use sqlx::Row as _;

use super::MediaLineChange;
use super::lines::apply_media_line;
use crate::call_audio::read_body;
use crate::{Result, Store, calls, clock};

/// The external id parts of the three media lines, as `CallAudioLine::external_id` writes them.
const MEDIA_LINE_PATTERNS: [&str; 3] = [
    "%:media\\_finalized:-:%",
    "%:media\\_archived:-:%",
    "%:media\\_purged:-:%",
];

/// What one replay did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MediaReplay {
    /// Lines that moved a record or recorded a delete.
    pub applied: usize,
    /// Lines that still change nothing: no call owns them yet, or the record refuses them.
    pub waiting: usize,
}

/// A record as the replay needs it: its state and whether the delete report is still open.
#[derive(Debug, Clone, Copy)]
struct KnownRecord {
    state: CallMedia,
    delete_reported: bool,
}

impl Store {
    /// Applies every stored media line that its record has not taken, in capture order and
    /// finalize, archive, purge order within one capture, under the call book lock. A line its
    /// record took already is skipped, so a run over a settled store sends no write.
    ///
    /// # Errors
    /// [`crate::Error::Corrupt`] for a stored body that is no call-audio line,
    /// [`crate::Error::StoredVariant`] or [`crate::Error::Database`].
    pub async fn replay_media_lines(&self) -> Result<MediaReplay> {
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let bodies: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT raw FROM observations WHERE source_id = $1 AND external_id LIKE ANY ($2)",
        )
        .bind(SourceKind::CallAudio.as_str())
        .bind(MEDIA_LINE_PATTERNS.as_slice())
        .fetch_all(&mut *transaction)
        .await?;
        let mut lines = bodies
            .iter()
            .map(|raw| read_body(raw))
            .collect::<Result<Vec<_>>>()?;
        lines.sort_by_key(capture_order);
        let records = known_records(&mut transaction).await?;
        let mut replay = MediaReplay::default();
        for line in lines.iter().filter(|line| is_waiting(line, &records)) {
            match apply_media_line(&mut transaction, line).await? {
                MediaLineChange::Moved(_) | MediaLineChange::DeleteReported => replay.applied += 1,
                MediaLineChange::NotDue
                | MediaLineChange::NoCall
                | MediaLineChange::NoRecord
                | MediaLineChange::EmptyDriveFolder
                | MediaLineChange::DeleteNotDue(_)
                | MediaLineChange::Refused(_) => replay.waiting += 1,
            }
        }
        transaction.commit().await?;
        Ok(replay)
    }
}

async fn known_records(
    connection: &mut sqlx::PgConnection,
) -> Result<BTreeMap<(String, Timestamp), KnownRecord>> {
    let rows = sqlx::query("SELECT call_key, media_at, state, purged_at FROM call_media")
        .fetch_all(connection)
        .await?;
    let mut records = BTreeMap::new();
    for row in &rows {
        let state = row.try_get::<String, _>("state")?.parse::<CallMedia>()?;
        let purged_at: Option<time::OffsetDateTime> = row.try_get("purged_at")?;
        records.insert(
            (
                row.try_get::<String, _>("call_key")?,
                clock::from_db(row.try_get("media_at")?, "media_at")?,
            ),
            KnownRecord {
                state,
                delete_reported: purged_at.is_some(),
            },
        );
    }
    Ok(records)
}

/// Whether the line's record has not taken it. Every line of a capture with no record waits, so
/// its finalize line makes the record and the later lines then apply to it.
fn is_waiting(line: &CallAudioLine, records: &BTreeMap<(String, Timestamp), KnownRecord>) -> bool {
    let Some((key, at)) = media_line_capture(line) else {
        return false;
    };
    let Some(record) = records.get(&(key.to_owned(), at)) else {
        return true;
    };
    match line {
        CallAudioLine::MediaArchived { .. } => record.state == CallMedia::Finalized,
        CallAudioLine::MediaPurged { .. } => {
            record.state == CallMedia::Purged && !record.delete_reported
        }
        CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::Diarization { .. } => false,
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
        CallAudioLine::MediaPurged { .. } => 2,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::Diarization { .. } => 3,
    };
    (media_line_capture(line).map(|(_, at)| at), rank)
}
