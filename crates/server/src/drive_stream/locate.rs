//! Which Drive file a meeting file is, from the store: the Drive id in an imported meeting's
//! media index, or the archive folder and manifest entry of a captured call. The file must be
//! one the meeting's recording lists, so a ticket opens nothing else in the owner's Drive.

use lifefs_core::{DriveFileId, GoogleEmail, MediaFile};
use lifefs_store::{ImportedDriveCopy, ImportedPlace, MeetingMedia};

use super::DriveReadScope;
use super::tickets::TicketBinding;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;
use crate::media::FinalizedFiles;
use crate::routes::meetings::library_failure;

/// Where Drive keeps one meeting file.
#[derive(Debug, Clone)]
pub enum DriveFileLocation {
    /// meeting-capture uploaded it; its media index names the Drive id.
    Imported(DriveFileId),
    /// lifefs archived it into the call's Drive folder; the manifest names its path, size and
    /// SHA-256, which find it there.
    Archived {
        folder: DriveFileId,
        file: MediaFile,
        /// The account whose Drive the archive step uploaded to. `None` when unknown.
        account: Option<GoogleEmail>,
    },
}

impl DriveFileLocation {
    /// The token scopes that may read the file, in the order an account tries them. An archived
    /// file is read with `drive.readonly` first (decision 129): `drive.file` lists only what the
    /// current OAuth client wrote, so after a client change it finds no file of an older copy.
    /// An account that holds only `drive.file` still reads the copies its own client wrote.
    pub const fn read_scopes(&self) -> &'static [DriveReadScope] {
        match self {
            Self::Imported(_) => &[DriveReadScope::AnyFile],
            Self::Archived { .. } => &[DriveReadScope::AnyFile, DriveReadScope::ArchiveFiles],
        }
    }
}

/// Where Drive keeps the file `binding` names.
///
/// # Errors
/// 404 when the meeting is unknown or deleted, its recording does not list the file, or Drive
/// holds no copy of it; 503 when the database cannot be reached.
pub async fn drive_file(
    app: &AppState,
    binding: &TicketBinding,
) -> Result<DriveFileLocation, ApiError> {
    let detail = app
        .library
        .meeting_detail(binding.meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "No meeting has this id."))?;
    match detail.media {
        MeetingMedia::Imported(_) => imported_copy(app, binding).await,
        MeetingMedia::Tracked(_) => {
            let call = detail.summary.call.ok_or_else(no_drive_copy)?;
            archived_copy(app, call, binding).await
        }
        MeetingMedia::Untracked => Err(no_drive_copy()),
    }
}

async fn imported_copy(
    app: &AppState,
    binding: &TicketBinding,
) -> Result<DriveFileLocation, ApiError> {
    let recording = app
        .library
        .imported_recording(binding.meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_drive_copy)?;
    recording
        .files
        .into_iter()
        .filter(|file| file.relative_path == binding.file)
        .find_map(|file| match file.place {
            ImportedPlace::Drive(ImportedDriveCopy::Linked(link))
            | ImportedPlace::MacAndDrive(ImportedDriveCopy::Linked(link)) => {
                Some(DriveFileLocation::Imported(link.file_id))
            }
            ImportedPlace::Drive(ImportedDriveCopy::IdUnreadable)
            | ImportedPlace::MacAndDrive(ImportedDriveCopy::IdUnreadable)
            | ImportedPlace::Mac => None,
        })
        .ok_or_else(no_drive_copy)
}

async fn archived_copy(
    app: &AppState,
    call: lifefs_core::CallId,
    binding: &TicketBinding,
) -> Result<DriveFileLocation, ApiError> {
    let record = app
        .media
        .call_media(call)
        .await
        .map_err(call_failure)?
        .ok_or_else(no_drive_copy)?;
    let folder = record.drive_folder_id.ok_or_else(no_drive_copy)?;
    let manifest = match record.files {
        FinalizedFiles::Written { manifest, .. } => manifest,
        FinalizedFiles::Failed => return Err(no_drive_copy()),
    };
    let file = manifest
        .files
        .into_iter()
        .find(|file| file.relative_path == binding.file)
        .ok_or_else(no_drive_copy)?;
    Ok(DriveFileLocation::Archived {
        folder,
        file,
        account: record.drive_account,
    })
}

fn no_drive_copy() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "The meeting's recording has no Drive copy of this file.",
    )
}
