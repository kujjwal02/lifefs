//! The delete of the files `check::releasable` named. A segment folder goes too once only its
//! playlist is left; a file the plan did not name keeps the folder.

use std::path::Path;

use super::FragmentsKept;
use super::check::Releasable;

/// What a pass freed.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Freed {
    pub(super) file_count: u64,
    pub(super) bytes: u64,
}

/// Deletes every named file; a file already gone counts as nothing. Every file is tried, so one
/// failure leaves no more files than it must.
///
/// # Errors
/// `DeleteFailed` when any file or emptied folder could not be removed.
pub(super) fn delete_fragments(releasable: &Releasable) -> Result<Freed, FragmentsKept> {
    let mut freed = Freed::default();
    let mut is_any_failed = false;
    for segment in &releasable.segments {
        for file in &segment.files {
            match remove_regular_file(file) {
                Ok(Some(bytes)) => {
                    freed.file_count += 1;
                    freed.bytes += bytes;
                }
                Ok(None) => {}
                Err(()) => is_any_failed = true,
            }
        }
        if remove_if_only_playlist(&segment.folder).is_err() {
            is_any_failed = true;
        }
    }
    if is_any_failed {
        tracing::warn!(
            video.fragment_count = freed.file_count,
            media.fragment_bytes_freed = freed.bytes,
            "a video fragment could not be deleted; the rest of the pass went on"
        );
        return Err(FragmentsKept::DeleteFailed);
    }
    Ok(freed)
}

/// The file's size when it was removed, `None` when it was gone. A file swapped for a symlink
/// since the check stays.
fn remove_regular_file(file: &Path) -> Result<Option<u64>, ()> {
    let metadata = match std::fs::symlink_metadata(file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !metadata.file_type().is_file() {
        return Err(());
    }
    match std::fs::remove_file(file) {
        Ok(()) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Removes the playlist and the folder when nothing else is left in it.
fn remove_if_only_playlist(segment_folder: &Path) -> std::io::Result<()> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(segment_folder)? {
        entries.push(entry?.file_name());
    }
    let is_only_playlist = entries
        .iter()
        .all(|name| name.as_os_str() == video_capture::PLAYLIST_FILE_NAME);
    if !is_only_playlist {
        return Ok(());
    }
    let playlist = segment_folder.join(video_capture::PLAYLIST_FILE_NAME);
    if std::fs::symlink_metadata(&playlist).is_ok_and(|metadata| metadata.file_type().is_file()) {
        std::fs::remove_file(&playlist)?;
    }
    std::fs::remove_dir(segment_folder)
}
