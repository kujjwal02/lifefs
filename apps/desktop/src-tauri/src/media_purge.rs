//! The desktop half of the media purge (decision D2). The server marks a call's media due for
//! purge 90 days after the call, only from `Archived` and only while `media.purge_enabled` is
//! on. This module asks the server for the marked records, deletes the local files of each,
//! and writes a `media_purged` line.
//!
//! This is the only code in the app that deletes a media file, and [`delete_media_file`] is its
//! only delete call. A file is deleted only when all of these hold:
//!
//! - The server listed the record in `GET /media/purge-due`, in state `Purged` with the delete
//!   still due, and `core::call_media::step` gives that state for `Archived` + `PurgeDue`.
//! - The record names the Drive folder of its verified archive.
//! - Every path in the manifest is a plain relative path, so nothing outside the call folder
//!   is named.
//! - Exactly one call folder of the record's call key holds every manifest file as a regular
//!   file with the manifest's size and SHA-256. The archive was verified against the same
//!   sizes and checksums, so the bytes deleted here are the bytes Drive holds.
//!
//! Anything else skips the record and deletes nothing. The finalize record stays in the folder:
//! it is small, and it lets a run that was killed between the delete and the outbox write find
//! the folder again and write the line. No folder is removed.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::call_media::step;
use lifefs_core::{
    CallAudioLine, CallKey, CallMedia, CallMediaEvent, MediaFile, MediaManifest, MediaRole,
    SourceKind,
};
use lifefs_outbox::{Outbox, PendingUpload};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::server::{ServerClient, ServerError};

/// The retention is counted in days, so a check every six hours is soon enough.
const PURGE_CHECK_INTERVAL: Duration = Duration::from_hours(6);
/// The first check waits until the app has started and the server is likely up.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(120);
const HASH_BUFFER_BYTES: usize = 64 * 1024;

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
    NoVerifiedArchive,
    /// A manifest path is absolute or leaves the call folder.
    UnsafePath,
    /// No folder of the call key holds the manifest's files, or more than one does.
    NoMatchingFolder,
}

impl Kept {
    const fn kind(self) -> &'static str {
        match self {
            Self::NotMarked => "media_purge.not_marked",
            Self::NoVerifiedArchive => "media_purge.no_verified_archive",
            Self::UnsafePath => "media_purge.unsafe_path",
            Self::NoMatchingFolder => "media_purge.no_matching_folder",
        }
    }
}

/// What a call folder holds of a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FolderMatch {
    /// Every manifest file is present with the manifest's size and checksum. `media` lists the
    /// files to delete.
    Complete { media: Vec<PathBuf> },
    /// The finalize record matches and every media file is gone: an earlier run deleted them.
    MediaGone,
    /// A file differs, is no regular file, or only some files are gone.
    Different,
}

/// What the purge does with one record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PurgePlan {
    Delete {
        media: Vec<PathBuf>,
    },
    /// The files are gone; only the `media_purged` line is left to write.
    ReportOnly,
    Keep(Kept),
}

/// Whether the purge deletes this role's file. The finalize record stays as the folder's proof
/// of which call it held.
const fn is_deleted_role(role: MediaRole) -> bool {
    match role {
        MediaRole::CallVideo
        | MediaRole::MixedAudio
        | MediaRole::LocalStem
        | MediaRole::RemoteStem => true,
        MediaRole::FinalizeRecord => false,
    }
}

/// The record-only checks: the server's mark, the archive, and the manifest paths.
fn record_refusal(record: &PurgeDueRecord) -> Option<Kept> {
    let marked = step(&CallMedia::Archived, &CallMediaEvent::PurgeDue);
    let is_due = match record.local_files {
        LocalFiles::DeleteDue => true,
        LocalFiles::OnDisk | LocalFiles::Deleted => false,
    };
    if marked != Ok(record.state) || !is_due {
        return Some(Kept::NotMarked);
    }
    let has_archive = record
        .drive_folder_id
        .as_deref()
        .is_some_and(|folder_id| !folder_id.is_empty());
    if !has_archive {
        return Some(Kept::NoVerifiedArchive);
    }
    let is_plain = |file: &MediaFile| {
        let mut parts = Path::new(&file.relative_path).components().peekable();
        parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_)))
    };
    let has_media = record
        .manifest
        .files
        .iter()
        .any(|file| is_deleted_role(file.role));
    if !has_media || !record.manifest.files.iter().all(is_plain) {
        return Some(Kept::UnsafePath);
    }
    None
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read_bytes = file.read(&mut buffer)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(buffer.get(..read_bytes).unwrap_or_default());
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(hex, "{byte:02x}").map_err(std::io::Error::other)?;
    }
    Ok(hex)
}

/// One manifest file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnDisk {
    Matches,
    Missing,
    Different,
}

/// A symlink is `Different`: the purge never follows a link out of the call folder.
fn file_on_disk(folder: &Path, file: &MediaFile) -> OnDisk {
    let path = folder.join(&file.relative_path);
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return OnDisk::Missing;
    };
    if !metadata.file_type().is_file() || metadata.len() != file.bytes {
        return OnDisk::Different;
    }
    match sha256_hex(&path) {
        Ok(found) if found.eq_ignore_ascii_case(&file.sha256) => OnDisk::Matches,
        Ok(_) | Err(_) => OnDisk::Different,
    }
}

fn folder_match(folder: &Path, manifest: &MediaManifest) -> FolderMatch {
    let checked: Vec<(&MediaFile, OnDisk)> = manifest
        .files
        .iter()
        .map(|file| (file, file_on_disk(folder, file)))
        .collect();
    let all_match = checked.iter().all(|(_, found)| *found == OnDisk::Matches);
    if all_match {
        let media = checked
            .iter()
            .filter(|(file, _)| is_deleted_role(file.role))
            .map(|(file, _)| folder.join(&file.relative_path))
            .collect();
        return FolderMatch::Complete { media };
    }
    let has_record = checked
        .iter()
        .any(|(file, found)| !is_deleted_role(file.role) && *found == OnDisk::Matches);
    let media_gone = checked.iter().all(|(file, found)| match found {
        OnDisk::Missing => is_deleted_role(file.role),
        OnDisk::Matches => !is_deleted_role(file.role),
        OnDisk::Different => false,
    });
    if has_record && media_gone {
        FolderMatch::MediaGone
    } else {
        FolderMatch::Different
    }
}

/// The folders of the record's call key under `calls_dir`. The supervisor names a call folder
/// `<call_key>-<started_at>`, and one key names every call of a recurring meeting, so the
/// manifest's checksums pick the folder.
fn folders_of_key(calls_dir: &Path, key: &CallKey) -> Vec<PathBuf> {
    let prefix = format!("{key}-");
    let Ok(entries) = std::fs::read_dir(calls_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect()
}

fn plan(calls_dir: &Path, record: &PurgeDueRecord) -> PurgePlan {
    if let Some(kept) = record_refusal(record) {
        return PurgePlan::Keep(kept);
    }
    let mut matches: Vec<FolderMatch> = folders_of_key(calls_dir, &record.call_key)
        .iter()
        .map(|folder| folder_match(folder, &record.manifest))
        .filter(|found| *found != FolderMatch::Different)
        .collect();
    match (matches.pop(), matches.is_empty()) {
        (Some(FolderMatch::Complete { media }), true) => PurgePlan::Delete { media },
        (Some(FolderMatch::MediaGone), true) => PurgePlan::ReportOnly,
        (Some(FolderMatch::Different) | None, _) | (Some(_), false) => {
            PurgePlan::Keep(Kept::NoMatchingFolder)
        }
    }
}

/// The one place the app deletes a media file. `path` comes from a [`PurgePlan::Delete`], so
/// it passed every check in the module doc.
fn delete_media_file(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

/// Queues the `media_purged` line, with the record's capture end time so the server joins it
/// to the same call.
fn report_purged(outbox: &Outbox, record: &PurgeDueRecord) -> bool {
    let line = CallAudioLine::MediaPurged {
        call_key: record.call_key.clone(),
        at: record.media_at,
    };
    let Ok(body) = serde_json::to_string(&line) else {
        return false;
    };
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
/// never reads "deleted" for files still on disk.
fn purge_record(calls_dir: &Path, outbox: &Outbox, record: &PurgeDueRecord) {
    let is_deleted = match plan(calls_dir, record) {
        PurgePlan::Delete { media } => media.iter().all(|path| delete_media_file(path).is_ok()),
        PurgePlan::ReportOnly => true,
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
