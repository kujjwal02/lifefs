//! Which records the purge may act on, and in which call folder: the record-only checks, then
//! the one folder of the call key whose files match the manifest.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::call_media::step;
use lifefs_core::{CallKey, CallMedia, CallMediaEvent, MediaManifest};
use serde::Deserialize;

use super::folder_match::{
    FolderMatch, folder_match, folders_of_key, is_deleted_role, is_plain_path,
};
use crate::call_folder_file::CallFolderFile;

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
pub(super) struct PurgeDueRecord {
    pub(super) call_key: CallKey,
    pub(super) media_at: Timestamp,
    pub(super) state: CallMedia,
    pub(super) manifest: MediaManifest,
    pub(super) drive_folder_id: Option<String>,
    #[serde(flatten)]
    local_files: LocalFiles,
}

/// Why a record's files stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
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
    pub(super) const fn kind(self) -> &'static str {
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
pub(super) enum PurgePlan {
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

pub(super) fn plan(calls_dir: &Path, record: &PurgeDueRecord) -> PurgePlan {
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
