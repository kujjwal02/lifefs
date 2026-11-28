//! Which call folder holds a purge record's files, and what of them is still there. Every file
//! is opened with no symlink followed and hashed through the open descriptor, and the delete
//! goes through the same descriptor's name, so the bytes checked are the bytes deleted.

use std::ffi::OsStr;
use std::io::Read as _;
use std::path::{Component, Path};

use lifefs_core::{CallKey, MediaFile, MediaManifest, Sha256Hex};
use sha2::{Digest as _, Sha256};

use super::scope::PurgeScope;
use crate::call_folder_file::{CallFolderFile, OpenRefusal};

const HASH_BUFFER_BYTES: usize = 64 * 1024;

/// What a call folder holds of a manifest.
#[derive(Debug)]
pub(super) enum FolderMatch {
    /// Every manifest file is present with the manifest's size and checksum. `media` holds the
    /// files the purge's scope deletes.
    Complete { media: Vec<CallFolderFile> },
    /// The files the scope keeps match, and of the files it deletes some match and the rest are
    /// gone: a run was killed mid-delete, or one delete failed. `media` holds the files left.
    Partial { media: Vec<CallFolderFile> },
    /// The files the scope keeps match and every file it deletes is gone: an earlier run deleted
    /// them.
    MediaGone,
    /// A file differs or is no regular file, a path goes through a symlink, or a file the scope
    /// keeps is gone while files it deletes are. A video purge so never runs on a folder whose
    /// stems are gone.
    Different,
}

/// One manifest file on disk.
#[derive(Debug)]
enum OnDisk {
    Matches(CallFolderFile),
    Missing,
    Different,
}

fn sha256_hex(file: &mut CallFolderFile) -> std::io::Result<Sha256Hex> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read_bytes = file.file().read(&mut buffer)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(buffer.get(..read_bytes).unwrap_or_default());
    }
    Ok(Sha256Hex::of_digest(&hasher.finalize().into()))
}

/// `relative_path` is a `MediaPath`, so its components are plain names.
fn file_on_disk(calls_dir: &Path, folder_name: &OsStr, file: &MediaFile) -> OnDisk {
    let components: Vec<&OsStr> = std::iter::once(folder_name)
        .chain(
            Path::new(file.relative_path.as_str())
                .components()
                .map(Component::as_os_str),
        )
        .collect();
    let mut opened = match CallFolderFile::open(calls_dir, &components) {
        Ok(opened) => opened,
        Err(OpenRefusal::Missing) => return OnDisk::Missing,
        Err(OpenRefusal::SymlinkInPath | OpenRefusal::NotAFile) => return OnDisk::Different,
    };
    if opened.opened_bytes() != file.bytes {
        return OnDisk::Different;
    }
    match sha256_hex(&mut opened) {
        Ok(found) if found == file.sha256 => OnDisk::Matches(opened),
        Ok(_) | Err(_) => OnDisk::Different,
    }
}

/// The files the scope keeps (the finalize record, and the stems in a video purge), against
/// the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeptOnDisk {
    NotInManifest,
    Matches,
    Missing,
}

pub(super) fn folder_match(
    calls_dir: &Path,
    folder_name: &OsStr,
    manifest: &MediaManifest,
    scope: PurgeScope,
) -> FolderMatch {
    let mut media = Vec::new();
    let mut kept = KeptOnDisk::NotInManifest;
    let mut missing_media_count = 0_usize;
    for file in &manifest.files {
        match (
            file_on_disk(calls_dir, folder_name, file),
            scope.deletes(file.role),
        ) {
            (OnDisk::Different, _) => return FolderMatch::Different,
            (OnDisk::Matches(opened), true) => media.push(opened),
            (OnDisk::Missing, true) => missing_media_count += 1,
            // A kept file that is missing outranks one that matches.
            (OnDisk::Matches(_), false) if kept == KeptOnDisk::NotInManifest => {
                kept = KeptOnDisk::Matches;
            }
            (OnDisk::Matches(_), false) => {}
            (OnDisk::Missing, false) => kept = KeptOnDisk::Missing,
        }
    }
    // Only matching kept files, the finalize record first, prove which call a folder with gone
    // files held.
    match (kept, missing_media_count, media.is_empty()) {
        (KeptOnDisk::NotInManifest | KeptOnDisk::Matches, 0, _) => FolderMatch::Complete { media },
        (KeptOnDisk::Matches, _, true) => FolderMatch::MediaGone,
        (KeptOnDisk::Matches, _, false) => FolderMatch::Partial { media },
        (KeptOnDisk::NotInManifest | KeptOnDisk::Missing, _, _) => FolderMatch::Different,
    }
}

/// The names of the record's call folders under `calls_dir`. The supervisor names a call folder
/// `<call_key>-<UTC start>`, and one key names every call of a recurring meeting, so the
/// manifest's checksums pick the folder. The key part must equal the key: a prefix match would
/// also take the folders of a longer key.
pub(super) fn folders_of_key(calls_dir: &Path, key: &CallKey) -> Vec<std::ffi::OsString> {
    let Ok(entries) = std::fs::read_dir(calls_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name())
        .filter(|name| {
            name.to_str()
                .is_some_and(|name| is_folder_of_key(name, key))
        })
        .collect()
}

fn is_folder_of_key(folder_name: &str, key: &CallKey) -> bool {
    lifefs_capture_supervisor::call_key_of_folder(folder_name).is_some_and(|found| found == *key)
}
