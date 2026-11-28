//! The media purge's delete of a call folder's video fragments. The purge deletes the call's
//! video (decision 112) or every media file with a verified Drive copy, and a fragment is video,
//! so the `NNN-video` folders directly in the call folder go. A folder `call.mp4` does not fully
//! hold has frames no verified Drive copy holds: with the video purge switch off it stays
//! (decision 126). Which folders those are comes from `check::segments_in_call_file`, the
//! checks the release pass makes, so the two never disagree on what `call.mp4` holds. A purge before this existed left every fragment; decision 119 covers those.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use lifefs_core::MediaManifest;

use super::check::segments_in_call_file;
use super::delete::Freed;
use super::release_log::{log_step, log_unplaced_unknown};
use super::{FragmentRelease, FragmentReleaseEvent, fragment_release, save_release};

/// What the media purge does with the segment folders `call.mp4` does not fully hold. The caller
/// gives it from the video purge switch (`media_video_purge_without_drive_copy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnplacedVideo {
    /// The switch is off: those folders stay, and the record lists them.
    Keep,
    /// The switch is on, the owner's consent to lose video: every folder goes.
    Delete,
}

/// Why the media purge could not delete a call folder's fragments.
#[derive(Debug, thiserror::Error)]
pub enum FragmentPurgeError {
    /// A segment folder holds a symlink or a folder. Nothing was deleted: the purge checks every
    /// segment folder before the first delete.
    #[error("{} is no regular file in a video segment folder", path.display())]
    UnsafePath { path: PathBuf },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Every segment folder went, and the record that says so was not written.
    #[error("the video fragment record was not written: {0}")]
    Record(#[source] crate::FinalizeError),
}

impl FragmentPurgeError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::UnsafePath { .. } => "media_purge.fragment_unsafe_path",
            Self::Io { .. } => "media_purge.fragment_io",
            Self::Record(_) => "media_purge.fragment_record_not_written",
        }
    }
}

/// Deletes the `NNN-video` folders directly in `folder` and records `Purged`. With
/// [`UnplacedVideo::Keep`] each folder `call.mp4` does not fully hold stays, by the checks the
/// release pass makes against `manifest`, the manifest the purge's gate verified. Every folder
/// stays when those checks cannot say which segments `call.mp4` holds: the record or plan does
/// not read or match, the manifest has no video, or `call.mp4` is shorter than its placed parts. A folder whose fragments
/// are purged already is left as it is, unless the purge kept folders and may now delete them.
/// The caller holds the folder's `archive.lock`, so no release pass, archive or restore works in
/// it meanwhile. Every folder to delete is checked before the first delete, so an unsafe entry
/// deletes nothing; after that every file is tried, so one failure leaves no more files than it
/// must.
///
/// # Errors
///
/// `UnsafePath` when a segment folder holds a symlink or a folder; `Io` when a file or folder
/// could not be read or removed; `Record` when the record could not be written. The record is
/// written only when every folder to delete went.
pub fn purge_fragments(
    folder: &Path,
    manifest: &MediaManifest,
    unplaced: UnplacedVideo,
    now: Timestamp,
) -> Result<(), FragmentPurgeError> {
    let current = fragment_release(folder);
    if is_purged_already(&current, unplaced) {
        return Ok(());
    }
    let segment_folders = segment_folders(folder)?;
    let kept = kept_segments(folder, manifest, unplaced, &segment_folders);
    let doomed: Vec<&PathBuf> = segment_folders
        .iter()
        .filter(|(segment, _)| !kept.contains(segment))
        .map(|(_, segment_folder)| segment_folder)
        .collect();
    for segment_folder in &doomed {
        refuse_unsafe_entry(segment_folder)?;
    }
    let mut freed = Freed::default();
    let mut first_error = None;
    for segment_folder in &doomed {
        if let Err(error) = remove_segment_folder(segment_folder, &mut freed) {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    let event = FragmentReleaseEvent::Purged {
        file_count: freed.file_count,
        bytes: freed.bytes,
        kept_unplaced_segments: kept.into_iter().collect(),
        at: now,
    };
    let Some(next) = super::step(&current, event) else {
        return Ok(());
    };
    log_step(&next);
    save_release(folder, &next).map_err(FragmentPurgeError::Record)
}

/// Whether the purge has nothing left to do: the record is `Purged` and kept no folder, or kept
/// some and must keep them still.
fn is_purged_already(current: &FragmentRelease, unplaced: UnplacedVideo) -> bool {
    match current {
        FragmentRelease::Purged {
            kept_unplaced_segments,
            ..
        } => match unplaced {
            UnplacedVideo::Keep => true,
            UnplacedVideo::Delete => kept_unplaced_segments.is_empty(),
        },
        FragmentRelease::Held
        | FragmentRelease::Kept { .. }
        | FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. } => false,
    }
}

/// The segment folders on disk that the purge keeps. With `Keep`, each one `call.mp4` does not
/// fully hold, or every one when the checks cannot say: no frame is lost on a doubt.
fn kept_segments(
    folder: &Path,
    manifest: &MediaManifest,
    unplaced: UnplacedVideo,
    segment_folders: &[(u32, PathBuf)],
) -> BTreeSet<u32> {
    match unplaced {
        UnplacedVideo::Delete => BTreeSet::new(),
        UnplacedVideo::Keep => {
            let on_disk = segment_folders.iter().map(|(segment, _)| *segment);
            match segments_in_call_file(folder, manifest) {
                Ok(held) => on_disk.filter(|segment| !held.contains(segment)).collect(),
                Err(reason) => {
                    log_unplaced_unknown(reason);
                    on_disk.collect()
                }
            }
        }
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> FragmentPurgeError {
    let path = path.to_path_buf();
    move |source| FragmentPurgeError::Io { path, source }
}

/// The real `NNN-video` folders directly in `folder`, with their segment numbers. A symlink
/// with such a name is no segment folder and stays.
fn segment_folders(folder: &Path) -> Result<Vec<(u32, PathBuf)>, FragmentPurgeError> {
    let mut segment_folders = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(io_error(folder))? {
        let entry = entry.map_err(io_error(folder))?;
        let segment = entry
            .file_name()
            .to_str()
            .and_then(video_capture::segment_number_of_folder);
        if let Some(segment) = segment
            && entry.file_type().map_err(io_error(folder))?.is_dir()
        {
            segment_folders.push((segment, entry.path()));
        }
    }
    Ok(segment_folders)
}

/// Refuses a segment folder that holds anything but regular files.
fn refuse_unsafe_entry(segment_folder: &Path) -> Result<(), FragmentPurgeError> {
    for entry in std::fs::read_dir(segment_folder).map_err(io_error(segment_folder))? {
        let entry = entry.map_err(io_error(segment_folder))?;
        let path = entry.path();
        if !entry.file_type().map_err(io_error(&path))?.is_file() {
            return Err(FragmentPurgeError::UnsafePath { path });
        }
    }
    Ok(())
}

/// Removes every regular file in `segment_folder`, then the folder. An entry that became
/// something else since the check stays, and so does the folder.
fn remove_segment_folder(
    segment_folder: &Path,
    freed: &mut Freed,
) -> Result<(), FragmentPurgeError> {
    let mut first_error = None;
    for entry in std::fs::read_dir(segment_folder).map_err(io_error(segment_folder))? {
        let entry = entry.map_err(io_error(segment_folder))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(io_error(&path))?;
        if !file_type.is_file() {
            first_error.get_or_insert(FragmentPurgeError::UnsafePath { path });
            continue;
        }
        let bytes = entry.metadata().map_err(io_error(&path))?.len();
        match std::fs::remove_file(&path) {
            Ok(()) => {
                freed.file_count += 1;
                freed.bytes += bytes;
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                first_error.get_or_insert(FragmentPurgeError::Io { path, source });
            }
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    std::fs::remove_dir(segment_folder).map_err(io_error(segment_folder))
}
