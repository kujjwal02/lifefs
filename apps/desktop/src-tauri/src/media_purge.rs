//! The desktop half of the media purge (decision D2). The server marks a call's media due for
//! purge 90 days after the call, only from `Archived` and only while `media.purge_enabled` is
//! on. This module asks the server for the marked records, deletes the local files of each,
//! and writes a `media_purged` line.
//!
//! This is the only code in the app that deletes a media file, and [`delete_media`] is its only
//! media delete call. A file is deleted only when all of these hold:
//!
//! - The server listed the record in `GET /media/purge-due`, in state `Purged` with the delete
//!   still due, and `core::call_media::step` gives that state for `Archived` + `PurgeDue`.
//! - The record's `media_at` is at least 90 days ago by this Mac's clock too.
//! - The record names the Drive folder of its verified archive.
//! - Every path in the manifest is a plain relative path, and no component of it on disk is a
//!   symlink, so nothing outside the call folder is named.
//! - Exactly one call folder of the record's call key holds every manifest file still there as
//!   a regular file with the manifest's size and SHA-256. The server verified the archive in
//!   `drive_folder_id` against the same sizes and checksums; this module trusts that the server
//!   joined the right archive to the record and checks only that the folder id is present.
//! - The file's name still names the file that was hashed, unchanged, just before the delete.
//!
//! Anything else skips the record and deletes nothing. A folder where some media files are gone
//! and the rest match, after a run killed mid-delete, has the rest deleted. The finalize record
//! stays in the folder: it is small, it is written only by the finalize run that made the
//! manifest, and it lets a run that was killed between the delete and the outbox write find the
//! folder again and write the line. No folder is removed.
//!
//! Before the first delete, the folder gets its purge record (`media-purge.json`), so it still
//! says what it held and when the media went. Once the media is gone, the records the desktop job left in the folder go too, through
//! `lifefs_desktop_jobs::delete_job_records`: they hold words, voice vectors and the call
//! language. The line is written only after both deletes.

mod folder_match;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::call_media::step;
use lifefs_core::{CallAudioLine, CallKey, CallMedia, CallMediaEvent, MediaManifest, SourceKind};
use lifefs_desktop_jobs::delete_job_records;
use lifefs_media_archive::PurgeRecord;
use lifefs_outbox::{Outbox, PendingUpload};
use serde::Deserialize;

use crate::call_folder_file::{CallFolderFile, RemoveOutcome};
use crate::server::{ServerClient, ServerError};
use folder_match::{FolderMatch, folder_match, folders_of_key, is_deleted_role, is_plain_path};

/// The retention is counted in days, so a check every six hours is soon enough.
const PURGE_CHECK_INTERVAL: Duration = Duration::from_hours(6);
/// The first check waits until the app has started and the server is likely up.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(120);
/// The server's `MEDIA_RETENTION_DAYS`. The desktop checks it again, so a server bug or a wrong
/// server clock cannot delete media early.
const MEDIA_RETENTION: SignedDuration = SignedDuration::from_hours(90 * 24);

/// Whether the server still waits for this Mac to delete the files: the `local_files` tag of
/// the server's `CallMediaView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "local_files", rename_all = "snake_case")]
enum LocalFiles {
    OnDisk,
    DeleteDue,
    Deleted,
}

/// One entry of `GET /media/purge-due`: the server's `CallMediaView`.
#[derive(Debug, Clone, Deserialize)]
struct PurgeDueRecord {
    call_key: CallKey,
    media_at: Timestamp,
    state: CallMedia,
    manifest: MediaManifest,
    drive_folder_id: Option<String>,
    #[serde(flatten)]
    local_files: LocalFiles,
}

/// Why a record's files stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// The record is not in the state `step` gives for a purge, or the delete is not due.
    NotMarked,
    /// The call ended less than 90 days ago by this Mac's clock.
    TooRecent,
    NoVerifiedArchive,
    /// A manifest path is absolute or leaves the call folder.
    UnsafePath,
    /// Two manifest entries name the same path.
    DuplicatePath,
    /// The manifest lists no media file.
    NoMedia,
    /// No folder of the call key holds the manifest's files, or more than one does.
    NoMatchingFolder,
}

impl Kept {
    const fn kind(self) -> &'static str {
        match self {
            Self::NotMarked => "media_purge.not_marked",
            Self::TooRecent => "media_purge.too_recent",
            Self::NoVerifiedArchive => "media_purge.no_verified_archive",
            Self::UnsafePath => "media_purge.unsafe_path",
            Self::DuplicatePath => "media_purge.duplicate_path",
            Self::NoMedia => "media_purge.no_media",
            Self::NoMatchingFolder => "media_purge.no_matching_folder",
        }
    }
}

/// What the purge does with one record. `folder` is the one call folder that matched.
#[derive(Debug)]
enum PurgePlan {
    Delete {
        folder: PathBuf,
        media: Vec<CallFolderFile>,
    },
    /// The media files are gone; the job records and the `media_purged` line are left.
    ReportOnly {
        folder: PathBuf,
    },
    Keep(Kept),
}

/// The record-only checks: the server's mark, the 90 days, the archive, and the manifest paths.
fn record_refusal(record: &PurgeDueRecord, now: Timestamp) -> Option<Kept> {
    let marked = step(&CallMedia::Archived, &CallMediaEvent::PurgeDue);
    let is_due = match record.local_files {
        LocalFiles::DeleteDue => true,
        LocalFiles::OnDisk | LocalFiles::Deleted => false,
    };
    if marked != Ok(record.state) || !is_due {
        return Some(Kept::NotMarked);
    }
    if now.duration_since(record.media_at) < MEDIA_RETENTION {
        return Some(Kept::TooRecent);
    }
    let has_archive = record
        .drive_folder_id
        .as_deref()
        .is_some_and(|folder_id| !folder_id.is_empty());
    if !has_archive {
        return Some(Kept::NoVerifiedArchive);
    }
    let files = &record.manifest.files;
    if !files.iter().any(|file| is_deleted_role(file.role)) {
        return Some(Kept::NoMedia);
    }
    if !files.iter().all(is_plain_path) {
        return Some(Kept::UnsafePath);
    }
    // A path listed twice opens one file twice; the second delete would find it gone.
    let paths: BTreeSet<&str> = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    if paths.len() != files.len() {
        return Some(Kept::DuplicatePath);
    }
    None
}

fn plan(calls_dir: &Path, record: &PurgeDueRecord) -> PurgePlan {
    if let Some(kept) = record_refusal(record, Timestamp::now()) {
        return PurgePlan::Keep(kept);
    }
    let mut matches: Vec<(OsString, FolderMatch)> = folders_of_key(calls_dir, &record.call_key)
        .into_iter()
        .map(|folder_name| {
            let found = folder_match(calls_dir, &folder_name, &record.manifest);
            (folder_name, found)
        })
        .filter(|(_, found)| !matches!(found, FolderMatch::Different))
        .collect();
    let only_match = matches.pop().filter(|_| matches.is_empty());
    match only_match {
        Some((folder_name, FolderMatch::Complete { media } | FolderMatch::Partial { media })) => {
            PurgePlan::Delete {
                folder: calls_dir.join(folder_name),
                media,
            }
        }
        Some((folder_name, FolderMatch::MediaGone)) => PurgePlan::ReportOnly {
            folder: calls_dir.join(folder_name),
        },
        Some((_, FolderMatch::Different)) | None => PurgePlan::Keep(Kept::NoMatchingFolder),
    }
}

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
    let Ok(body) = serde_json::to_string(&line) else {
        crate::log::error(
            "media_purge.line_not_serialized",
            "the media_purged line did not serialize",
        );
        return false;
    };
    // The caller logs `media_purge.report_failed`; `OutboxError` has no fixed kind to add.
    outbox
        .enqueue(PendingUpload {
            source: SourceKind::CallAudio,
            external_id: line.external_id(),
            stream_key: record.call_key.as_str().to_owned(),
            observed_at: Timestamp::now(),
            body,
        })
        .is_ok()
}

/// Purges one record. The line is written only after every delete succeeded, so the server
/// never reads "deleted" for files still on disk, and a failed delete is tried again at the next
/// check.
fn purge_record(calls_dir: &Path, outbox: &Outbox, record: &PurgeDueRecord) {
    let (folder, is_deleted) = match plan(calls_dir, record) {
        PurgePlan::Delete { folder, .. } if !has_purge_record(&folder, record) => return,
        // Every file is tried, so one failure leaves no more files than it must.
        PurgePlan::Delete { folder, media } => {
            let failed_count = media
                .into_iter()
                .map(delete_media)
                .filter(|is_deleted| !is_deleted)
                .count();
            (folder, failed_count == 0)
        }
        PurgePlan::ReportOnly { folder } => (folder, true),
        PurgePlan::Keep(kept) => {
            crate::log::warn(kept.kind(), "a call's media is not purged; its files stay");
            return;
        }
    };
    if !is_deleted {
        crate::log::warn(
            "media_purge.delete_failed",
            "a media file could not be deleted; the purge of its call is not reported",
        );
        return;
    }
    if let Err(error) = delete_job_records(&folder) {
        crate::log::warn(
            error.kind(),
            "a job record could not be deleted; the purge of its call is not reported",
        );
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

async fn purge_due(server: &ServerClient) -> Result<Vec<PurgeDueRecord>, ServerError> {
    let request = server.request(reqwest::Method::GET, "/media/purge-due")?;
    ServerClient::send(request)
        .await?
        .json()
        .await
        .map_err(ServerError::Reply)
}

async fn check_once(calls_dir: &Path, outbox: &Arc<Outbox>, server: &ServerClient) {
    let records = match purge_due(server).await {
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
    let (calls_dir, outbox) = (calls_dir.to_path_buf(), Arc::clone(outbox));
    // Hashing a call's video blocks for seconds.
    let purged = tokio::task::spawn_blocking(move || {
        for record in &records {
            purge_record(&calls_dir, &outbox, record);
        }
    })
    .await;
    if purged.is_err() {
        crate::log::error("media_purge.panicked", "the media purge check panicked");
    }
}

/// Checks the server's purge list after start and then every six hours, for as long as the app
/// runs. `server` gives the current client, so a reconnect is followed.
pub async fn run(
    calls_dir: PathBuf,
    outbox: Arc<Outbox>,
    server: impl Fn() -> ServerClient + Send + 'static,
) {
    tokio::time::sleep(FIRST_CHECK_DELAY).await;
    let mut tick = tokio::time::interval(PURGE_CHECK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        check_once(&calls_dir, &outbox, &server()).await;
    }
}
