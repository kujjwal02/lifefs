//! Which records the purge may act on, and in which call folder: the record-only checks, then
//! the one folder of the call key whose files match the manifest.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{
    CallKey, CallMedia, CaptureEnd, DriveFileId, GoogleEmail, MediaManifest, PurgeKept,
};
use lifefs_settings::MediaRetention;
use serde::Deserialize;

use super::folder_match::{FolderMatch, folder_match, folders_of_key};
use super::scope::{Approved, PurgeScope, VideoPurgeWithoutCopy};
use crate::call_folder_file::CallFolderFile;

/// Whether the server still waits for this Mac to delete the files: the `local_files` tag of
/// the server's `CallMediaView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "local_files", rename_all = "snake_case")]
enum LocalFiles {
    OnDisk,
    DeleteDue,
    /// Due, and an earlier pass kept the files for `reason`; this pass tries again.
    Kept {
        reason: PurgeKept,
    },
    Deleted,
    /// Decision 112: the video went and the stems stayed.
    VideoDeleted,
    EraseDue,
    Erased,
}

/// One entry of `POST /media/purge-due`: the server's `CallMediaView`.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct PurgeDueRecord {
    pub(super) call_key: CallKey,
    pub(super) media_at: CaptureEnd,
    pub(super) state: CallMedia,
    pub(super) manifest: MediaManifest,
    pub(super) drive_folder_id: Option<DriveFileId>,
    /// The account whose Drive holds the copy. Absent when the server does not know it.
    #[serde(default)]
    pub(super) drive_account: Option<GoogleEmail>,
    /// The last restore from Drive, by this Mac's clock. The retention counts from it too.
    restored_at: Option<Timestamp>,
    #[serde(flatten)]
    local_files: LocalFiles,
}

impl PurgeDueRecord {
    /// Whether the server already holds `reason` as the last report, so a line would only add
    /// an observation every pass.
    pub(super) fn is_kept_for(&self, reason: PurgeKept) -> bool {
        self.local_files == LocalFiles::Kept { reason }
    }
}

/// Why a record's files stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
    /// The record is not in the state `step` gives for a purge, the delete is not due, or it is
    /// a video purge while this Mac's switch is off. There is no purge to report on.
    NotMarked,
    /// A marked record the pass keeps, for the reason its `media_purge_kept` line gives.
    Refused(PurgeKept),
}

impl Kept {
    pub(super) const fn kind(self) -> &'static str {
        match self {
            Self::NotMarked => "media_purge.not_marked",
            Self::Refused(PurgeKept::TooRecent) => "media_purge.too_recent",
            Self::Refused(PurgeKept::NoArchiveFolder) => "media_purge.no_archive_folder",
            Self::Refused(PurgeKept::DuplicatePath) => "media_purge.duplicate_path",
            Self::Refused(PurgeKept::NoMedia) => "media_purge.no_media",
            Self::Refused(PurgeKept::NoMatchingFolder) => "media_purge.no_matching_folder",
            Self::Refused(PurgeKept::ArchiveNotVerified) => "media_purge.archive_not_verified",
            Self::Refused(PurgeKept::JobOpen) => "media_purge.job_not_done",
            Self::Refused(PurgeKept::DeleteFailed) => "media_purge.delete_failed",
            Self::Refused(PurgeKept::ArchiveOff) => "media_purge.archive_off",
            Self::Refused(PurgeKept::DriveNeedsConsent) => "media_purge.drive_needs_consent",
            Self::Refused(PurgeKept::OtherDriveFolder) => "media_purge.other_drive_folder",
            Self::Refused(PurgeKept::LocalFault) => "media_purge.local_fault",
            Self::Refused(PurgeKept::UnsafeFragmentPath) => "media_purge.fragment_unsafe_path",
        }
    }
}

/// What the purge does with one record. `folder` is the one call folder that matched.
#[derive(Debug)]
pub(super) enum PurgePlan {
    Delete {
        folder: PathBuf,
        media: Vec<CallFolderFile>,
        approved: Approved,
    },
    /// The files the scope deletes are gone; what follows them, and the `media_purged` line,
    /// are left.
    ReportOnly {
        folder: PathBuf,
        scope: PurgeScope,
    },
    Keep(Kept),
}

/// The record-only checks: the server's mark, the retention, the archive or the owner's video
/// switch, and the manifest paths. Gives what the delete may go on.
///
/// The retention is checked again here from the capture end and the last restore, so a server
/// bug or a wrong server clock cannot delete media early. A video purge is checked against this
/// Mac's switch too, so a server that marked a call while the switch was on deletes nothing
/// once it is off.
fn record_refusal(
    record: &PurgeDueRecord,
    now: Timestamp,
    retention: MediaRetention,
    video_purge: VideoPurgeWithoutCopy,
) -> Result<Approved, Kept> {
    let is_due = match record.local_files {
        LocalFiles::DeleteDue | LocalFiles::Kept { .. } => true,
        LocalFiles::OnDisk
        | LocalFiles::Deleted
        | LocalFiles::VideoDeleted
        | LocalFiles::EraseDue
        | LocalFiles::Erased => false,
    };
    let Some(scope) = PurgeScope::of(record.state).filter(|_| is_due) else {
        return Err(Kept::NotMarked);
    };
    if scope == PurgeScope::VideoOnly && video_purge == VideoPurgeWithoutCopy::Off {
        return Err(Kept::NotMarked);
    }
    let retention = SignedDuration::from_hours(i64::from(retention.days()) * 24);
    let kept_since = record
        .restored_at
        .map_or(record.media_at.timestamp(), |restored_at| {
            restored_at.max(record.media_at.timestamp())
        });
    if now.duration_since(kept_since) < retention {
        return Err(Kept::Refused(PurgeKept::TooRecent));
    }
    let approved = match scope {
        PurgeScope::AllMedia => {
            let Some(drive_folder_id) = &record.drive_folder_id else {
                return Err(Kept::Refused(PurgeKept::NoArchiveFolder));
            };
            Approved::AllMedia {
                drive_folder_id: drive_folder_id.clone(),
            }
        }
        PurgeScope::VideoOnly => Approved::VideoOnly,
    };
    let files = &record.manifest.files;
    if !files.iter().any(|file| scope.deletes(file.role)) {
        return Err(Kept::Refused(PurgeKept::NoMedia));
    }
    // A path listed twice opens one file twice; the second delete would find it gone.
    let paths: BTreeSet<&str> = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    if paths.len() != files.len() {
        return Err(Kept::Refused(PurgeKept::DuplicatePath));
    }
    Ok(approved)
}

pub(super) fn plan(
    calls_dir: &Path,
    record: &PurgeDueRecord,
    retention: MediaRetention,
    video_purge: VideoPurgeWithoutCopy,
) -> PurgePlan {
    let approved = match record_refusal(record, Timestamp::now(), retention, video_purge) {
        Ok(approved) => approved,
        Err(kept) => return PurgePlan::Keep(kept),
    };
    let scope = approved.scope();
    let mut matches: Vec<(OsString, FolderMatch)> = folders_of_key(calls_dir, &record.call_key)
        .into_iter()
        .map(|folder_name| {
            let found = folder_match(calls_dir, &folder_name, &record.manifest, scope);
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
                approved,
            }
        }
        Some((folder_name, FolderMatch::MediaGone)) => PurgePlan::ReportOnly {
            folder: calls_dir.join(folder_name),
            scope,
        },
        Some((_, FolderMatch::Different)) | None => {
            PurgePlan::Keep(Kept::Refused(PurgeKept::NoMatchingFolder))
        }
    }
}
