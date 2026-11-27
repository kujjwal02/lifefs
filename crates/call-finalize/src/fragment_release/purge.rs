//! The media purge's delete of a call folder's video fragments. The purge deletes the call's
//! video (decision 112) or every media file with a verified Drive copy, and a fragment is video
//! whether `call.mp4` holds it or not, so every `NNN-video` folder directly in the call folder
//! goes. A purge before this existed left them; decision 119 covers those.

use std::path::{Path, PathBuf};

use jiff::Timestamp;

use super::delete::Freed;
use super::release_log::log_step;
use super::{FragmentRelease, FragmentReleaseEvent, fragment_release, save_release};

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

/// Deletes every `NNN-video` folder directly in `folder` and records `Purged`. A folder whose
/// fragments are purged already is left as it is. The caller holds the folder's
/// `archive.lock`, so no release pass, archive or restore works in it meanwhile. Every segment
/// folder is checked before the first delete, so an unsafe entry deletes nothing; after that
/// every file is tried, so one failure leaves no more files than it must.
///
/// # Errors
///
/// `UnsafePath` when a segment folder holds a symlink or a folder; `Io` when a file or folder
/// could not be read or removed; `Record` when the record could not be written. The record is
/// written only when every segment folder went.
pub fn purge_fragments(folder: &Path, now: Timestamp) -> Result<(), FragmentPurgeError> {
    let current = fragment_release(folder);
    if matches!(current, FragmentRelease::Purged { .. }) {
        return Ok(());
    }
    let segment_folders = segment_folders(folder)?;
    for segment_folder in &segment_folders {
        refuse_unsafe_entry(segment_folder)?;
    }
    let mut freed = Freed::default();
    let mut first_error = None;
    for segment_folder in &segment_folders {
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
        at: now,
    };
    let Some(next) = super::step(&current, event) else {
        return Ok(());
    };
    log_step(&next);
    save_release(folder, &next).map_err(FragmentPurgeError::Record)
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> FragmentPurgeError {
    let path = path.to_path_buf();
    move |source| FragmentPurgeError::Io { path, source }
}

/// The real `NNN-video` folders directly in `folder`. A symlink with such a name is no segment
/// folder and stays.
fn segment_folders(folder: &Path) -> Result<Vec<PathBuf>, FragmentPurgeError> {
    let mut segment_folders = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(io_error(folder))? {
        let entry = entry.map_err(io_error(folder))?;
        let is_segment_name = entry
            .file_name()
            .to_str()
            .and_then(video_capture::segment_number_of_folder)
            .is_some();
        if is_segment_name && entry.file_type().map_err(io_error(folder))?.is_dir() {
            segment_folders.push(entry.path());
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
