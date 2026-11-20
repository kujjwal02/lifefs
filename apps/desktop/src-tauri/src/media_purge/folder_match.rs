//! Which call folder holds a purge record's files, and what of them is still there. Every file
//! is opened with no symlink followed and hashed through the open descriptor, and the delete
//! goes through the same descriptor's name, so the bytes checked are the bytes deleted.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Component, Path};

use lifefs_core::{CallKey, MediaFile, MediaManifest, MediaRole};
use sha2::{Digest as _, Sha256};

use crate::call_folder_file::{CallFolderFile, OpenRefusal};

const HASH_BUFFER_BYTES: usize = 64 * 1024;

/// What a call folder holds of a manifest.
#[derive(Debug)]
pub(super) enum FolderMatch {
    /// Every manifest file is present with the manifest's size and checksum. `media` holds the
    /// files to delete.
    Complete { media: Vec<CallFolderFile> },
    /// The finalize record matches, and of the media files some match and the rest are gone: a
    /// run was killed mid-delete, or one delete failed. `media` holds the files left.
    Partial { media: Vec<CallFolderFile> },
    /// The finalize record matches and every media file is gone: an earlier run deleted them.
    MediaGone,
    /// A file differs or is no regular file, a path goes through a symlink, or the finalize
    /// record is gone while media files are.
    Different,
}

/// Whether the purge deletes this role's file. The finalize record stays as the folder's proof
/// of which call it held.
pub(super) const fn is_deleted_role(role: MediaRole) -> bool {
    match role {
        MediaRole::CallVideo
        | MediaRole::MixedAudio
        | MediaRole::LocalStem
        | MediaRole::RemoteStem => true,
        MediaRole::FinalizeRecord => false,
    }
}

/// Whether a manifest path is relative and made of plain names only.
pub(super) fn is_plain_path(file: &MediaFile) -> bool {
    let mut parts = Path::new(&file.relative_path).components().peekable();
    parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_)))
}

/// One manifest file on disk.
#[derive(Debug)]
enum OnDisk {
    Matches(CallFolderFile),
    Missing,
    Different,
}

fn sha256_hex(file: &mut CallFolderFile) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read_bytes = file.file().read(&mut buffer)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(buffer.get(..read_bytes).unwrap_or_default());
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(hex, "{byte:02x}").map_err(std::io::Error::other)?;
    }
    Ok(hex)
}

/// `relative_path` passed [`is_plain_path`], so its components are plain names.
fn file_on_disk(calls_dir: &Path, folder_name: &OsStr, file: &MediaFile) -> OnDisk {
    let components: Vec<&OsStr> = std::iter::once(folder_name)
        .chain(
            Path::new(&file.relative_path)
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
        Ok(found) if found.eq_ignore_ascii_case(&file.sha256) => OnDisk::Matches(opened),
        Ok(_) | Err(_) => OnDisk::Different,
    }
}

/// The finalize record of a folder, against the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordOnDisk {
    NotInManifest,
    Matches,
    Missing,
}

pub(super) fn folder_match(
    calls_dir: &Path,
    folder_name: &OsStr,
    manifest: &MediaManifest,
) -> FolderMatch {
    let mut media = Vec::new();
    let mut record = RecordOnDisk::NotInManifest;
    let mut missing_media_count = 0_usize;
    for file in &manifest.files {
        match (
            file_on_disk(calls_dir, folder_name, file),
            is_deleted_role(file.role),
        ) {
            (OnDisk::Different, _) => return FolderMatch::Different,
            (OnDisk::Matches(opened), true) => media.push(opened),
            (OnDisk::Missing, true) => missing_media_count += 1,
            // A second record entry that is missing outranks one that matches.
            (OnDisk::Matches(_), false) if record == RecordOnDisk::NotInManifest => {
                record = RecordOnDisk::Matches;
            }
            (OnDisk::Matches(_), false) => {}
            (OnDisk::Missing, false) => record = RecordOnDisk::Missing,
        }
    }
    // Only a matching finalize record proves which call a folder with gone files held.
    match (record, missing_media_count, media.is_empty()) {
        (RecordOnDisk::NotInManifest | RecordOnDisk::Matches, 0, _) => {
            FolderMatch::Complete { media }
        }
        (RecordOnDisk::Matches, _, true) => FolderMatch::MediaGone,
        (RecordOnDisk::Matches, _, false) => FolderMatch::Partial { media },
        (RecordOnDisk::NotInManifest | RecordOnDisk::Missing, _, _) => FolderMatch::Different,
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
