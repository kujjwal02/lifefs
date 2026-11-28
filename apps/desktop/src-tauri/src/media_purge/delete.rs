//! The deletes of one record's purge: the video fragments, the media files, then the job
//! records. `delete_media` is the one media file delete of the retention purge.

use std::path::Path;

use lifefs_core::{MediaManifest, PurgeKept};
use lifefs_desktop_jobs::{
    FragmentPurgeError, UnplacedVideo, delete_job_records, purge_video_fragments,
};

use super::scope::{PurgeScope, VideoPurgeWithoutCopy};
use crate::call_folder_file::{CallFolderFile, RemoveOutcome};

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

/// Deletes the video fragments, then the media files, then, in a purge of every file, the job
/// records. `switch` decides whether a purge of every file deletes the segment folders `call.mp4`
/// does not fully hold too; a video purge runs only with it on, so it deletes them.
/// `manifest` is the record's manifest the gate verified, which says what `call.mp4` holds.
/// A fragment delete that fails gives its reason and leaves every media file. A failed media
/// delete gives `delete_failed`. A failed job record delete gives no reason: the media is gone,
/// and the next pass finds the folder as report-only.
pub(super) fn delete_folder_media(
    folder: &Path,
    manifest: &MediaManifest,
    media: Vec<CallFolderFile>,
    scope: PurgeScope,
    switch: VideoPurgeWithoutCopy,
) -> Result<(), Option<PurgeKept>> {
    let unplaced = match scope {
        PurgeScope::AllMedia => switch.unplaced_video(),
        // The purge checked the switch is on under the `archive.lock`: the owner's consent.
        PurgeScope::VideoOnly => UnplacedVideo::Delete,
    };
    if let Err(error) = purge_video_fragments(folder, manifest, unplaced) {
        crate::log::warn(
            error.kind(),
            "a video fragment could not be deleted; the call's media stays",
        );
        return Err(Some(fragment_kept_reason(&error)));
    }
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
    if let Err(error) = delete_job_records_in(folder, scope) {
        crate::log::warn(
            error.kind(),
            "a job record could not be deleted; the purge of its call is not reported",
        );
        return Err(None);
    }
    Ok(())
}

const fn fragment_kept_reason(error: &FragmentPurgeError) -> PurgeKept {
    match error {
        FragmentPurgeError::UnsafePath { .. } => PurgeKept::UnsafeFragmentPath,
        FragmentPurgeError::Io { .. } => PurgeKept::DeleteFailed,
        FragmentPurgeError::Record(_) => PurgeKept::LocalFault,
    }
}

/// A video purge keeps the stems, so it keeps what the job heard in them.
fn delete_job_records_in(
    folder: &Path,
    scope: PurgeScope,
) -> Result<(), lifefs_desktop_jobs::DesktopJobError> {
    match scope {
        PurgeScope::AllMedia => delete_job_records(folder),
        PurgeScope::VideoOnly => Ok(()),
    }
}
