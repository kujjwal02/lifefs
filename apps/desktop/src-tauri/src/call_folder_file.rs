//! A file inside a call folder, opened one path component at a time with no symlink followed.
//! The media protocol reads through it and the media purge hashes and deletes through it, so a
//! process that swaps a symlink into the media folder between a check and the use cannot point
//! either at a file outside the folder.
//!
//! Hand-written over `rustix` because `cap-std` is not in the dependency tree and the walk is
//! short: `openat` with `O_NOFOLLOW` on each component, from the call media folder down.

use std::ffi::OsStr;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;

/// Why no file was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRefusal {
    /// A component does not exist.
    Missing,
    /// A component is a symlink.
    SymlinkInPath,
    /// A component cannot be opened, a folder component is a file, or the last component is not
    /// a regular file.
    NotAFile,
}

/// What a delete did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveOutcome {
    Removed,
    /// The name now holds another file than the one opened, so nothing was deleted.
    Replaced,
}

/// An open regular file, with its folder held open so a delete removes the name the file was
/// opened by and no other.
#[derive(Debug)]
pub struct CallFolderFile {
    folder: OwnedFd,
    name: Box<OsStr>,
    file: File,
    opened: Stat,
}

impl CallFolderFile {
    /// Opens `components` in order under `root`. `root` itself may be a symlink, since the user
    /// may move the data folder; no component below it may be.
    ///
    /// # Errors
    ///
    /// `Missing` for an empty list or a missing component, `SymlinkInPath` when a component is a
    /// symlink, `NotAFile` for any other failure.
    pub fn open(root: &Path, components: &[&OsStr]) -> Result<Self, OpenRefusal> {
        let (name, folders) = components.split_last().ok_or(OpenRefusal::Missing)?;
        let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let mut folder =
            rustix::fs::openat(CWD, root, directory, Mode::empty()).map_err(refusal)?;
        for component in folders {
            folder = rustix::fs::openat(
                &folder,
                *component,
                directory | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|errno| folder_refusal(&folder, component, errno))?;
        }
        // `NONBLOCK` keeps a FIFO from blocking the open; a regular file ignores it.
        let file_flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(&folder, *name, file_flags, Mode::empty()).map_err(refusal)?;
        let opened = rustix::fs::fstat(&fd).map_err(refusal)?;
        if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile {
            return Err(OpenRefusal::NotAFile);
        }
        Ok(Self {
            folder,
            name: (*name).into(),
            file: File::from(fd),
            opened,
        })
    }

    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    /// The length when the file was opened.
    pub fn opened_bytes(&self) -> u64 {
        u64::try_from(self.opened.st_size).unwrap_or_default()
    }

    /// The length now, from the open descriptor.
    pub fn current_bytes(&self) -> Option<u64> {
        rustix::fs::fstat(&self.file)
            .ok()
            .and_then(|stat| u64::try_from(stat.st_size).ok())
    }

    /// Deletes the file's name when it still names the file that was opened, unchanged since.
    /// A swap between this check and the delete is still possible; it needs a writer racing a
    /// few microseconds, where the check without it allowed any time.
    ///
    /// # Errors
    ///
    /// When the name cannot be read or deleted.
    pub fn remove_if_unchanged(self) -> std::io::Result<RemoveOutcome> {
        let now = rustix::fs::fstat(&self.file)?;
        let named = rustix::fs::statat(&self.folder, &*self.name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !is_same_content(&self.opened, &now) || !is_same_content(&self.opened, &named) {
            return Ok(RemoveOutcome::Replaced);
        }
        rustix::fs::unlinkat(&self.folder, &*self.name, AtFlags::empty())?;
        Ok(RemoveOutcome::Removed)
    }
}

// The same inode with the same size, modified time and change time: no write and no swap since
// the open. A process can set the modified time back; only the kernel sets the change time.
fn is_same_content(opened: &Stat, now: &Stat) -> bool {
    opened.st_dev == now.st_dev
        && opened.st_ino == now.st_ino
        && opened.st_size == now.st_size
        && opened.st_mtime == now.st_mtime
        && opened.st_mtime_nsec == now.st_mtime_nsec
        && opened.st_ctime == now.st_ctime
        && opened.st_ctime_nsec == now.st_ctime_nsec
}

// macOS gives `ENOTDIR` for `O_DIRECTORY | O_NOFOLLOW` on a symlink, the same as for a file, so
// the component is looked at again to tell the two apart.
fn folder_refusal(folder: &OwnedFd, component: &OsStr, errno: Errno) -> OpenRefusal {
    let is_symlink = errno == Errno::NOTDIR
        && rustix::fs::statat(folder, component, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Symlink);
    if is_symlink {
        OpenRefusal::SymlinkInPath
    } else {
        refusal(errno)
    }
}

// `O_NOFOLLOW` on a symlink gives `ELOOP`. `ENOTDIR`, a file used as a folder, and every other
// error count as no file.
fn refusal(errno: Errno) -> OpenRefusal {
    if errno == Errno::LOOP {
        OpenRefusal::SymlinkInPath
    } else if errno == Errno::NOENT {
        OpenRefusal::Missing
    } else {
        OpenRefusal::NotAFile
    }
}
