//! The crash rule every video file follows. A file is written to `.NAME.partial` and fsynced,
//! then renamed to `NAME`, then its folder is fsynced. Repair reads a `.partial` file by that
//! rule, so the writer and repair share these names.

use std::fs::File;
use std::io::Write as _;
use std::path::Path;

use crate::VideoWriterError;

pub(crate) fn partial_name(file: &str) -> String {
    format!(".{file}.partial")
}

/// The fragment a partial file stands for, as `00007.m4s` for `.00007.m4s.partial`.
pub(crate) fn final_name_of_partial(partial: &str) -> Option<&str> {
    partial.strip_prefix('.')?.strip_suffix(".partial")
}

/// On macOS `sync_all` is `F_FULLFSYNC`, so the bytes reach the disk, not only its cache.
pub(crate) fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), VideoWriterError> {
    File::create(path)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .map_err(|source| VideoWriterError::Io {
            path: path.to_owned(),
            source,
        })
}

/// Writes a file that is either whole or absent after a crash.
pub(crate) fn write_durably(dir: &Path, file: &str, bytes: &[u8]) -> Result<(), VideoWriterError> {
    let partial_path = dir.join(partial_name(file));
    write_synced(&partial_path, bytes)?;
    let final_path = dir.join(file);
    std::fs::rename(&partial_path, &final_path).map_err(|source| VideoWriterError::Io {
        path: final_path,
        source,
    })?;
    sync_folder(dir)
}

#[cfg(unix)]
pub(crate) fn sync_folder(folder: &Path) -> Result<(), VideoWriterError> {
    File::open(folder)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| VideoWriterError::Io {
            path: folder.to_owned(),
            source,
        })
}

/// Windows cannot open a folder as a file to flush it. NTFS journals the rename itself.
#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "matches the Unix version's signature"
)]
pub(crate) fn sync_folder(_folder: &Path) -> Result<(), VideoWriterError> {
    Ok(())
}
