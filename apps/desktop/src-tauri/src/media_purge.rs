//! The desktop half of the media purge (decision D2). The server marks a call's media due for
//! purge once the desktop setting `media_retention_days` has passed after the call (decision
//! 84), only from `Archived` and only while `media.purge_enabled` is on. This module sends the
//! retention, gets the marked records, deletes the local files of each, and writes a
//! `media_purged` line. A record it keeps gets a `media_purge_kept` line with the reason.
//!
//! This is the only code in the app that deletes a media file, and [`delete_media`] is its only
//! media delete call. A file is deleted only when all of these hold:
//!
//! - The server listed the record in `POST /media/purge-due`, in state `Purged` with the delete
//!   still due, and `core::call_media::step` gives that state for `Archived` + `PurgeDue`.
//! - The record's `media_at` is at least the retention period ago by this Mac's clock too.
//! - The record names the Drive folder of its verified archive.
//! - Every path in the manifest is a plain relative path, and no component of it on disk is a
//!   symlink, so nothing outside the call folder is named.
//! - Exactly one call folder of the record's call key holds every manifest file still there as
//!   a regular file with the manifest's size and SHA-256.
//! - Drive holds every manifest file now, in the record's Drive folder, by the receipt the
//!   archive step left in the folder (`ArchiveCheck::verify`, through `verify_call`). A folder
//!   with no receipt, archived before receipts stayed in the folder, gets it built again from
//!   the Drive folder first. A folder the owner trashed on Drive keeps its local copy.
//! - The folder's desktop job is done, and `close_for_purge` marks it so no run starts again
//!   and writes records after the purge.
//! - The purge holds the folder's `archive.lock` from the Drive check to the last delete, so no
//!   archive, restore or erase run works in the folder meanwhile.
//! - The file's name still names the file that was hashed, unchanged, just before the delete.
//!
//! Anything else skips the record and deletes nothing. A folder where some media files are gone
//! and the rest match, after a run killed mid-delete, has the rest deleted. The finalize record
//! stays in the folder: it is small, it is written only by the finalize run that made the
//! manifest, and it lets a run that was killed between the delete and the outbox write find the
//! folder again and write the line. No folder is removed.
//!
//! Before the first delete, the folder gets its purge record (`media-purge.json`), so it still
//! says what it held and when the media went. Once the media is gone, the records the desktop
//! job left in the folder go too, through `lifefs_desktop_jobs::delete_job_records`: they hold
//! words, voice vectors and the call language. The line is written only after both deletes.

mod folder_match;
mod plan;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, DriveFileId, PurgeKept, SourceKind};
use lifefs_desktop_jobs::{ArchiveCheck, DesktopJobQueue, delete_job_records};
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{ArchiveLock, PurgeRecord};
use lifefs_outbox::{Outbox, PendingUpload};
use lifefs_settings::MediaRetention;
use serde::Serialize;

use crate::call_folder_file::{CallFolderFile, RemoveOutcome};
use crate::server::{ServerClient, ServerError};
use plan::{Kept, PurgeDueRecord, PurgePlan, plan};

/// The retention is counted in days, so a check every six hours is soon enough.
const PURGE_CHECK_INTERVAL: Duration = Duration::from_hours(6);
/// The first check waits until the app has started and the server is likely up.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(120);

/// The one place the app deletes a media file. `file` comes from a [`PurgePlan::Delete`], so it
/// passed every check in the module doc but the last, which runs here.
fn delete_media(file: CallFolderFile) -> bool {
    match file.remove_if_unchanged() {
        Ok(RemoveOutcome::Removed) => true,
        Ok(RemoveOutcome::Replaced) => {
            crate::log::warn(
                "media_purge.file_replaced",
                "a media file changed after its checksum was read; it stays",
            );
            false
        }
        Err(error) => {
            crate::log::warn(
                delete_error_kind(&error),
                "a media file could not be deleted; it stays",
            );
            false
        }
    }
}

fn delete_error_kind(error: &std::io::Error) -> &'static str {
    // `ErrorKind` is open-ended, so the two kinds worth their own line are picked out by value.
    let kind = error.kind();
    if kind == std::io::ErrorKind::NotFound {
        "media_purge.delete_not_found"
    } else if kind == std::io::ErrorKind::PermissionDenied {
        "media_purge.delete_denied"
    } else {
        "media_purge.delete_io_error"
    }
}

/// Whether `folder` holds its purge record, written now when it does not. A record a killed
/// run wrote stays, with its first purge time.
fn has_purge_record(folder: &Path, record: &PurgeDueRecord) -> bool {
    if PurgeRecord::read(folder).is_some() {
        return true;
    }
    match PurgeRecord::new(Timestamp::now(), record.media_at).write(folder) {
        Ok(()) => true,
        Err(error) => {
            crate::log::warn(
                error.log_fields().error_kind,
                "the purge record could not be written; the call's media stays",
            );
            false
        }
    }
}

/// Queues the `media_purged` line, with the record's capture end time so the server joins it
/// to the same call.
fn report_purged(outbox: &Outbox, record: &PurgeDueRecord) -> bool {
    let line = CallAudioLine::MediaPurged {
        call_key: record.call_key.clone(),
        at: record.media_at,
    };
    enqueue_line(outbox, &line)
}

/// Queues the `media_purge_kept` line for a record the pass keeps, when `reason` has one and
/// the server does not hold it already. A line that is not queued only hides the reason; the
/// next pass reports again.
fn report_kept(outbox: &Outbox, record: &PurgeDueRecord, reason: Option<PurgeKept>) {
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

fn enqueue_line(outbox: &Outbox, line: &CallAudioLine) -> bool {
    let Ok(body) = serde_json::to_string(line) else {
        crate::log::error(
            "media_purge.line_not_serialized",
            "a media purge line did not serialize",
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

/// What a check needs beside the record: the Drive check, the job queue, and the runtime the
/// Drive check runs on from the purge's blocking thread. One gate serves one run, so the run
/// asks the server for one Drive grant.
struct PurgeGate {
    archive: ArchiveCheck,
    queue: DesktopJobQueue,
    runtime: tokio::runtime::Handle,
}

/// What a matched folder still holds for the purge.
enum FolderLeft {
    /// Media files, archived in the record's Drive folder.
    Media { drive_folder_id: DriveFileId },
    /// The media went in an earlier run; the job records and the line are left.
    RecordsOnly,
}

impl PurgeGate {
    /// Whether the folder's files may go: the job has finished, Drive holds the archive (when
    /// media is left), and the job is closed.
    /// Gives the reason the files stay when it does not open.
    fn opens(
        &self,
        folder: &Path,
        record: &PurgeDueRecord,
        left: &FolderLeft,
    ) -> Result<(), Option<PurgeKept>> {
        let verify = || match left {
            FolderLeft::Media { drive_folder_id } => self.runtime.block_on(self.archive.verify(
                folder,
                &record.manifest,
                drive_folder_id,
            )),
            FolderLeft::RecordsOnly => Ok(()),
        };
        let gate = self
            .queue
            .refuse_unfinished_job(folder)
            .and_then(|()| verify())
            .and_then(|()| self.queue.close_for_purge(&record.call_key, folder));
        gate.map_err(|refusal| {
            crate::log::warn(
                refusal.kind(),
                "a call's media is not purged; its files stay",
            );
            refusal.kept_reason()
        })
    }
}

/// Deletes the media files, then the job records. A failed media delete gives `delete_failed`.
/// A failed job record delete gives no reason: the media is gone, and the next pass finds the
/// folder as report-only.
fn delete_folder_media(folder: &Path, media: Vec<CallFolderFile>) -> Result<(), Option<PurgeKept>> {
    // Every file is tried, so one failure leaves no more files than it must.
    let failed_count = media
        .into_iter()
        .map(delete_media)
        .filter(|is_deleted| !is_deleted)
        .count();
    if failed_count > 0 {
        crate::log::warn(
            "media_purge.delete_failed",
            "a media file could not be deleted; the purge of its call is not reported",
        );
        return Err(Some(PurgeKept::DeleteFailed));
    }
    if let Err(error) = delete_job_records(folder) {
        crate::log::warn(
            error.kind(),
            "a job record could not be deleted; the purge of its call is not reported",
        );
        return Err(None);
    }
    Ok(())
}

/// Purges one record. The line is written only after every delete succeeded, so the server
/// never reads "deleted" for files still on disk, and a failed delete is tried again at the next
/// check.
fn purge_record(
    calls_dir: &Path,
    outbox: &Outbox,
    gate: &PurgeGate,
    record: &PurgeDueRecord,
    retention: MediaRetention,
) {
    let (folder, media, left) = match plan(calls_dir, record, retention) {
        PurgePlan::Delete {
            folder,
            media,
            drive_folder_id,
        } => (folder, media, FolderLeft::Media { drive_folder_id }),
        PurgePlan::ReportOnly { folder } => (folder, Vec::new(), FolderLeft::RecordsOnly),
        PurgePlan::Keep(kept) => {
            crate::log::warn(kept.kind(), "a call's media is not purged; its files stay");
            let reason = match kept {
                Kept::NotMarked => None,
                Kept::Refused(reason) => Some(reason),
            };
            report_kept(outbox, record, reason);
            return;
        }
    };
    // Held to the last delete. A run that finds the folder busy tries again at the next check.
    let _lock = match ArchiveLock::take(&folder) {
        Ok(lock) => lock,
        Err(error) => {
            crate::log::warn(
                error.log_fields().error_kind,
                "a call folder is busy or its archive lock failed; its media is not purged now",
            );
            return;
        }
    };
    if let Err(reason) = gate.opens(&folder, record, &left) {
        report_kept(outbox, record, reason);
        return;
    }
    // A purge record that cannot be written is a fault of this Mac with its own warning.
    if !has_purge_record(&folder, record) {
        return;
    }
    if let Err(reason) = delete_folder_media(&folder, media) {
        report_kept(outbox, record, reason);
        return;
    }
    if report_purged(outbox, record) {
        tracing::info!(
            lifecycle.name = "call_media",
            lifecycle.to = "purged",
            "deleted a call's local media files after its verified archive"
        );
    } else {
        crate::log::warn(
            "media_purge.report_failed",
            "the media_purged line was not queued; the next check writes it",
        );
    }
}

/// The body of `POST /media/purge-due`.
#[derive(Serialize)]
struct PurgeDueRequest {
    retention_days: MediaRetention,
}

async fn purge_due(
    server: &ServerClient,
    retention: MediaRetention,
) -> Result<Vec<PurgeDueRecord>, ServerError> {
    let request = server
        .request(reqwest::Method::POST, "/media/purge-due")?
        .json(&PurgeDueRequest {
            retention_days: retention,
        });
    ServerClient::send(request)
        .await?
        .json()
        .await
        .map_err(ServerError::Reply)
}

fn purge_gate(server: &ServerClient, queue_file: &Path) -> Option<PurgeGate> {
    let Some(token_path) = server.token_path() else {
        crate::log::debug(
            "media_purge.no_token_path",
            "no home folder, so no media purge",
        );
        return None;
    };
    let archive = ArchiveCheck::new(
        server.base_url().as_str(),
        DeviceTokenFile::at(token_path.to_path_buf()),
    );
    let queue = DesktopJobQueue::open(queue_file);
    match (archive, queue) {
        (Ok(archive), Ok(queue)) => Some(PurgeGate {
            archive,
            queue,
            runtime: tokio::runtime::Handle::current(),
        }),
        (Err(error), _) | (_, Err(error)) => {
            crate::log::warn(error.kind(), "the media purge could not start its checks");
            None
        }
    }
}

async fn check_once(
    calls_dir: &Path,
    queue_file: &Path,
    outbox: &Arc<Outbox>,
    server: &ServerClient,
    retention: MediaRetention,
) {
    let records = match purge_due(server, retention).await {
        Ok(records) => records,
        // A reply that does not parse would stop every purge with no other sign.
        Err(error @ ServerError::Reply(_)) => {
            crate::log::warn(error.kind(), "the media purge list did not parse");
            return;
        }
        Err(error) => {
            crate::log::debug(error.kind(), "the media purge list could not be read");
            return;
        }
    };
    if records.is_empty() {
        return;
    }
    let Some(gate) = purge_gate(server, queue_file) else {
        return;
    };
    let (calls_dir, outbox) = (calls_dir.to_path_buf(), Arc::clone(outbox));
    // Hashing a call's video blocks for seconds.
    let purged = tokio::task::spawn_blocking(move || {
        for record in &records {
            purge_record(&calls_dir, &outbox, &gate, record, retention);
        }
    })
    .await;
    if purged.is_err() {
        crate::log::error("media_purge.panicked", "the media purge check panicked");
    }
}

/// Checks the server's purge list after start and then every six hours, for as long as the app
/// runs. `server` gives the current client, so a reconnect is followed, and `retention` the
/// current `media_retention_days`, so a changed setting counts at the next check. `queue_file`
/// is the desktop job queue.
pub async fn run(
    calls_dir: PathBuf,
    queue_file: PathBuf,
    outbox: Arc<Outbox>,
    server: impl Fn() -> ServerClient + Send + 'static,
    retention: impl Fn() -> MediaRetention + Send + 'static,
) {
    tokio::time::sleep(FIRST_CHECK_DELAY).await;
    let mut tick = tokio::time::interval(PURGE_CHECK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        check_once(&calls_dir, &queue_file, &outbox, &server(), retention()).await;
    }
}
