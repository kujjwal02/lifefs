//! mc's `drive.json`: which media of a call folder is on Google Drive, and whether the local
//! copies are gone. Mirrors mc `call-folder::drive_record` version 1.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::DriveFileId;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::calls::stem_role;
use crate::error::ImportError;
use crate::files;
use crate::records::{CallArchive, DriveCopy, MediaFile, MediaPlacement, MediaRole};

const DRIVE_RECORD_VERSION: u32 = 1;

pub(crate) enum DriveRecordFile {
    Absent,
    Read(StoredDriveRecord),
    /// `at` is the serde path of the field that failed, never its value.
    Unreadable {
        at: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "fields typed IgnoredAny are read only to accept the stored shape"
)]
pub(crate) struct StoredDriveRecord {
    version: u32,
    account: String,
    folder_id: IgnoredAny,
    folder_path: IgnoredAny,
    state: StoredState,
    files: Vec<StoredFile>,
    mixed_stem_names: Vec<String>,
    /// Upload session URIs grant the upload, so they are never kept.
    pending_sessions: IgnoredAny,
    restored_at: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
enum StoredState {
    Uploading,
    Uploaded,
    MediaDeleted { deleted_at: Timestamp },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredFileKind {
    Video,
    Stem,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "fields typed IgnoredAny are read only to accept the stored shape"
)]
struct StoredFile {
    local_name: String,
    drive_name: String,
    kind: StoredFileKind,
    /// Parsed here, so a drive.json with an id that is no Drive id is unreadable at import, and
    /// the store never holds one.
    file_id: DriveFileId,
    size_bytes: u64,
    md5: String,
    local_md5: IgnoredAny,
    web_view_link: Option<String>,
    uploaded_at: IgnoredAny,
}

pub(crate) async fn read_drive_record(path: &Path) -> Result<DriveRecordFile, ImportError> {
    if !files::exists(path).await? {
        return Ok(DriveRecordFile::Absent);
    }
    let text = files::read_text(path).await?;
    let mut deserializer = serde_json::Deserializer::from_str(&text);
    Ok(
        match serde_path_to_error::deserialize::<_, StoredDriveRecord>(&mut deserializer) {
            Ok(record) if record.version == DRIVE_RECORD_VERSION => DriveRecordFile::Read(record),
            Ok(_) => DriveRecordFile::Unreadable {
                at: "version".to_owned(),
            },
            Err(error) => DriveRecordFile::Unreadable {
                at: error.path().to_string(),
            },
        },
    )
}

/// Adds the Drive copy to each local file that has one, and an entry for each archived file
/// whose local copy is gone. Returns the folder's archive state, or the serde path of a field
/// whose value names no known media file.
pub(crate) fn merge_drive_copies(
    record: StoredDriveRecord,
    local: &mut Vec<MediaFile>,
) -> Result<CallArchive, String> {
    for stored in record.files {
        let role = match stored.kind {
            StoredFileKind::Video => Some(MediaRole::CallVideo),
            StoredFileKind::Stem => stem_role(&stored.local_name),
        }
        .ok_or_else(|| "files.local_name".to_owned())?;
        let copy = DriveCopy {
            account: record.account.clone(),
            file_id: stored.file_id,
            drive_name: stored.drive_name,
            size_bytes: stored.size_bytes,
            md5: stored.md5,
            web_view_link: stored.web_view_link,
        };
        match local
            .iter_mut()
            .find(|file| file.relative_path == stored.local_name)
        {
            Some(file) => {
                let MediaPlacement::Local { size_bytes } = file.placement else {
                    return Err("files.local_name".to_owned());
                };
                file.placement = MediaPlacement::LocalAndDrive { size_bytes, copy };
            }
            None => local.push(MediaFile {
                relative_path: stored.local_name,
                role,
                placement: MediaPlacement::Drive { copy },
            }),
        }
    }
    for name in record.mixed_stem_names {
        if local.iter().any(|file| file.relative_path == name) {
            continue;
        }
        let role = stem_role(&name).ok_or_else(|| "mixed_stem_names".to_owned())?;
        local.push(MediaFile {
            relative_path: name,
            role,
            placement: MediaPlacement::InVideoMix,
        });
    }
    Ok(match record.state {
        StoredState::Uploading => CallArchive::Uploading,
        StoredState::Uploaded => CallArchive::Uploaded,
        StoredState::MediaDeleted { deleted_at } => CallArchive::MediaDeleted { deleted_at },
    })
}
