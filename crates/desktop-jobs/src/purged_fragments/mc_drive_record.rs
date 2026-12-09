//! meeting-capture's `drive.json`, read only for whether its archive verified a Drive copy of
//! `call.mp4` and then deleted the local media. mc wrote it at commit `9ea7e3a`
//! (`call-folder/src/drive_record.rs`); no library reads it, and `lifefs-import-mc` reads it
//! for the store, asynchronously, with every field. Only the fields this check needs are read.

use std::path::Path;

use serde::Deserialize;

const DRIVE_RECORD_FILE_NAME: &str = "drive.json";

/// The only version mc wrote.
const DRIVE_RECORD_VERSION: u32 = 1;

#[derive(Deserialize)]
struct StoredRecord {
    version: u32,
    state: StoredState,
    files: Vec<StoredFile>,
}

#[derive(Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
enum StoredState {
    Uploading,
    Uploaded,
    MediaDeleted,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredFileKind {
    Video,
    Stem,
}

#[derive(Deserialize)]
struct StoredFile {
    local_name: String,
    kind: StoredFileKind,
    /// Of the Drive copy, as Drive reported it after the upload.
    md5: String,
    /// Of the local file before the upload.
    local_md5: String,
}

/// What mc's record says of the folder's video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum McVideoCopy {
    /// The folder has no `drive.json`: mc archived nothing.
    NoRecord,
    /// The record does not read, or is of another version.
    Unreadable,
    /// The archive has not deleted the local media.
    NotDeleted,
    /// The local media went, and the record lists no `call.mp4` whose Drive MD5 equals the MD5
    /// of the file it uploaded.
    NoVerifiedVideo,
    /// The local media went after Drive returned the MD5 of `call.mp4` as it was on the Mac.
    Verified,
}

/// mc's verdict on the Drive copy of the folder's `call_file_name`.
pub(super) fn mc_video_copy(folder: &Path, call_file_name: &str) -> McVideoCopy {
    let text = match std::fs::read_to_string(folder.join(DRIVE_RECORD_FILE_NAME)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return McVideoCopy::NoRecord,
        Err(_) => return McVideoCopy::Unreadable,
    };
    let Ok(record) = serde_json::from_str::<StoredRecord>(&text) else {
        return McVideoCopy::Unreadable;
    };
    if record.version != DRIVE_RECORD_VERSION {
        return McVideoCopy::Unreadable;
    }
    match record.state {
        StoredState::Uploading | StoredState::Uploaded => return McVideoCopy::NotDeleted,
        StoredState::MediaDeleted => {}
    }
    let is_verified = record.files.iter().any(|file| {
        let is_video = match file.kind {
            StoredFileKind::Video => true,
            StoredFileKind::Stem => false,
        };
        is_video
            && file.local_name == call_file_name
            && is_md5_hex(&file.md5)
            && file.md5.eq_ignore_ascii_case(&file.local_md5)
    });
    if is_verified {
        McVideoCopy::Verified
    } else {
        McVideoCopy::NoVerifiedVideo
    }
}

fn is_md5_hex(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}
