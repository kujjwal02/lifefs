//! Which records the purge may act on, and in which call folder: the record-only checks, then
//! the one folder of the call key whose files match the manifest.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::call_media::step;
use lifefs_core::{CallKey, CallMedia, CallMediaEvent, CaptureEnd, MediaManifest, PurgeKept};
use lifefs_settings::MediaRetention;
use serde::Deserialize;

use super::folder_match::{FolderMatch, folder_match, folders_of_key, is_deleted_role};
use crate::call_folder_file::CallFolderFile;

/// Whether the server still waits for this Mac to delete the files: the `local_files` tag of
/// the server's `CallMediaView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "local_files", rename_all = "snake_case")]
enum LocalFiles {
    OnDisk,
    DeleteDue,
    /// Due, and an earlier pass kept the files; this pass tries again.
    Kept,
    Deleted,
}

/// One entry of `GET /media/purge-due`: the server's `CallMediaView`.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct PurgeDueRecord {
    pub(super) call_key: CallKey,
    pub(super) media_at: CaptureEnd,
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
    /// The call ended less than the retention period ago by this Mac's clock.
    TooRecent,
    /// The record names no Drive folder, so no archive can be checked.
    NoArchiveFolder,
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
            Self::NoArchiveFolder => "media_purge.no_archive_folder",
            Self::DuplicatePath => "media_purge.duplicate_path",
            Self::NoMedia => "media_purge.no_media",
            Self::NoMatchingFolder => "media_purge.no_matching_folder",
        }
    }

    /// The reason the `media_purge_kept` line gives. A record the server has not marked gets
    /// no line: there is no purge to report on.
    pub(super) const fn reported(self) -> Option<PurgeKept> {
        match self {
            Self::NotMarked => None,
            Self::TooRecent => Some(PurgeKept::TooRecent),
            Self::NoArchiveFolder => Some(PurgeKept::NoArchiveFolder),
            Self::DuplicatePath => Some(PurgeKept::DuplicatePath),
            Self::NoMedia => Some(PurgeKept::NoMedia),
            Self::NoMatchingFolder => Some(PurgeKept::NoMatchingFolder),
        }
    }
}

/// What the purge does with one record. `folder` is the one call folder that matched.
#[derive(Debug)]
pub(super) enum PurgePlan {
    Delete {
        folder: PathBuf,
        media: Vec<CallFolderFile>,
        /// The record's Drive folder, which the archive check compares with the receipt.
        drive_folder_id: String,
    },
    /// The media files are gone; the job records and the `media_purged` line are left.
    ReportOnly {
        folder: PathBuf,
    },
    Keep(Kept),
}

/// The record-only checks: the server's mark, the retention, the archive, and the manifest
/// paths. Gives the record's Drive folder id when every check passes.
///
/// The retention is checked again here, so a server bug or a wrong server clock cannot delete
/// media early.
fn record_refusal(
    record: &PurgeDueRecord,
    now: Timestamp,
    retention: MediaRetention,
) -> Result<&str, Kept> {
    let marked = step(&CallMedia::Archived, &CallMediaEvent::PurgeDue);
    let is_due = match record.local_files {
        LocalFiles::DeleteDue | LocalFiles::Kept => true,
        LocalFiles::OnDisk | LocalFiles::Deleted => false,
    };
    if marked != Ok(record.state) || !is_due {
        return Err(Kept::NotMarked);
    }
    let retention = SignedDuration::from_hours(i64::from(retention.days()) * 24);
    if now.duration_since(record.media_at.timestamp()) < retention {
        return Err(Kept::TooRecent);
    }
    let Some(drive_folder_id) = record
        .drive_folder_id
        .as_deref()
        .filter(|folder_id| !folder_id.is_empty())
    else {
        return Err(Kept::NoArchiveFolder);
    };
    let files = &record.manifest.files;
    if !files.iter().any(|file| is_deleted_role(file.role)) {
        return Err(Kept::NoMedia);
    }
    // A path listed twice opens one file twice; the second delete would find it gone.
    let paths: BTreeSet<&str> = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    if paths.len() != files.len() {
        return Err(Kept::DuplicatePath);
    }
    Ok(drive_folder_id)
}

pub(super) fn plan(
    calls_dir: &Path,
    record: &PurgeDueRecord,
    retention: MediaRetention,
) -> PurgePlan {
    let drive_folder_id = match record_refusal(record, Timestamp::now(), retention) {
        Ok(drive_folder_id) => drive_folder_id.to_owned(),
        Err(kept) => return PurgePlan::Keep(kept),
    };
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
                drive_folder_id,
            }
        }
        Some((folder_name, FolderMatch::MediaGone)) => PurgePlan::ReportOnly {
            folder: calls_dir.join(folder_name),
        },
        Some((_, FolderMatch::Different)) | None => PurgePlan::Keep(Kept::NoMatchingFolder),
    }
}
