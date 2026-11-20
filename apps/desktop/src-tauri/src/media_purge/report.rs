//! The outbox lines a purge pass writes: `media_purged` for a deleted record,
//! `media_purge_kept` for one it keeps, with the reason, and `media_erased` for an erase.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, PurgeKept, SourceKind};
use lifefs_outbox::{Outbox, PendingUpload};

use super::plan::PurgeDueRecord;

/// Queues the `media_purged` line, with the record's capture end time so the server joins it
/// to the same call, and the delete's time, which the server orders against a restore.
pub(super) fn report_purged(outbox: &Outbox, record: &PurgeDueRecord) -> bool {
    let line = CallAudioLine::MediaPurged {
        call_key: record.call_key.clone(),
        at: record.media_at,
        reported_at: Some(Timestamp::now()),
    };
    enqueue_line(outbox, &line)
}

/// Queues the `media_purge_kept` line for a record the pass keeps, when `reason` has one and
/// the server does not hold it already. A line that is not queued only hides the reason; the
/// next pass reports again.
pub(super) fn report_kept(outbox: &Outbox, record: &PurgeDueRecord, reason: Option<PurgeKept>) {
    let Some(reason) = reason.filter(|reason| !record.is_kept_for(*reason)) else {
        return;
    };
    let line = CallAudioLine::MediaPurgeKept {
        call_key: record.call_key.clone(),
        at: record.media_at,
        reported_at: Timestamp::now(),
        reason,
    };
    if !enqueue_line(outbox, &line) {
        crate::log::warn(
            "media_purge.kept_report_failed",
            "the media_purge_kept line was not queued; the next check writes it",
        );
    }
}

pub(super) fn enqueue_line(outbox: &Outbox, line: &CallAudioLine) -> bool {
    let Ok(body) = serde_json::to_string(line) else {
        crate::log::error(
            "media_purge.line_not_serialized",
            "a media purge or erase line did not serialize",
        );
        return false;
    };
    // The caller logs a fixed kind; `OutboxError` has no fixed kind to add.
    outbox
        .enqueue(PendingUpload {
            source: SourceKind::CallAudio,
            external_id: line.external_id(),
            stream_key: line.call_key().as_str().to_owned(),
            observed_at: Timestamp::now(),
            body,
        })
        .is_ok()
}
