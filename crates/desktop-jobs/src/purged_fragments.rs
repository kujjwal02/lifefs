//! The one-time delete of the video fragments that purged calls left (decision 119). A purge
//! from before the purge deleted fragments, and meeting-capture's archive, deleted `call.mp4`
//! and left every `NNN-video` folder. Those fragments go only from a call folder whose
//! `call.mp4` Drive holds with a verified hash:
//!
//! - lifefs: the folder's purge record says its media went, and the archive receipt names
//!   `call.mp4` in its own form with the size and SHA-256 of the media manifest. The archive
//!   writes the receipt only after Drive reported that size and SHA-256.
//! - meeting-capture: `drive.json` says the local media went, and lists `call.mp4` with the
//!   Drive copy's MD5 equal to the MD5 of the file it uploaded.
//!
//! Fragments of any other folder stay, and so do those a media purge with the fragment delete
//! kept on purpose (decision 126). In a folder that no such purge took, a segment folder that
//! `call.mp4` did not fully hold goes too, as decision 119 reads: the call's video is gone, and
//! its fragments are what is left.
//!
//! The pass has two runs. [`plan_purged_fragments`] is the dry run: it lists, by call folder and
//! byte count, what it would delete, and deletes nothing. [`delete_planned_fragments`] takes that
//! plan and deletes exactly it: a folder that no longer qualifies, or holds other fragments than
//! the plan measured, keeps every file.

mod mc_drive_record;

use std::path::{Path, PathBuf};

use call_finalize::{
    HeldFolder, HeldFragments, OUTPUT_FILE_NAME, held_fragments, is_purged_already,
    purge_purged_call_fragments,
};
use jiff::Timestamp;
use lifefs_core::MediaManifest;
use lifefs_media_archive::{ArchiveLock, ArchiveReceipt, DriveForm, PurgeRecord};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::step_record::{MANIFEST_FILE_NAME, RECEIPT_FILE_NAME, saved_record};
use mc_drive_record::{McVideoCopy, mc_video_copy};

/// Raised when the plan's layout changes; a delete run refuses a plan of another version.
const PLAN_SCHEMA_VERSION: u32 = 1;

/// Which record proves the Drive copy of a call's video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifiedVideoCopy {
    /// lifefs's purge record and archive receipt.
    ArchiveReceipt,
    /// meeting-capture's `drive.json`.
    McDriveRecord,
}

/// Why a call folder with fragments is not in the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FragmentsStay {
    /// `call.mp4` is still in the folder: the release pass and the media purge own it.
    CallFileOnMac,
    /// A media purge with the fragment delete took the folder and kept these segment folders,
    /// which `call.mp4` did not fully hold (decision 126).
    KeptByPurge,
    /// No purge record and no mc record says the call's media went.
    NotPurged,
    /// The media went, and no record proves a verified Drive copy of `call.mp4`.
    NoVerifiedCopy,
    /// A record or a segment folder could not be read, or a segment folder holds a link or a
    /// folder.
    Unreadable,
}

/// One call folder the delete run empties of fragments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCall {
    /// The call folder's name, the call's id on this Mac.
    pub call_folder: String,
    pub copy: VerifiedVideoCopy,
    pub fragments: HeldFragments,
}

/// A call folder with fragments that the plan leaves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StayingCall {
    pub call_folder: String,
    pub reason: FragmentsStay,
}

/// The dry run's list. The delete run reads it back from the file the dry run wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FragmentsPlan {
    pub schema_version: u32,
    pub calls_dir: PathBuf,
    pub planned_at: Timestamp,
    pub calls: Vec<PlannedCall>,
    pub staying: Vec<StayingCall>,
}

/// What the delete run did with one planned call.
#[derive(Debug)]
pub enum PlannedDelete {
    /// The fragments went.
    Deleted { freed: HeldFragments },
    /// The folder no longer qualifies; nothing went.
    NoLongerQualifies { reason: FragmentsStay },
    /// The folder's job, the app or a capture holds it; nothing went.
    Busy,
    /// The folder changed since the plan, or a delete failed. `kind` is the `error.kind`.
    Refused { kind: &'static str },
}

/// Lists every call folder in `calls_dir` whose fragments the delete run would remove, with
/// their size, and every folder with fragments that stays, with why. Deletes nothing.
///
/// # Errors
///
/// `ReadFile` when `calls_dir` cannot be listed.
pub fn plan_purged_fragments(calls_dir: &Path) -> Result<FragmentsPlan, DesktopJobError> {
    let mut plan = FragmentsPlan {
        schema_version: PLAN_SCHEMA_VERSION,
        calls_dir: calls_dir.to_path_buf(),
        planned_at: Timestamp::now(),
        calls: Vec::new(),
        staying: Vec::new(),
    };
    for (call_folder, folder) in call_folders(calls_dir)? {
        let fragments = match held_fragments(&folder) {
            Ok(fragments) if fragments.segments.is_empty() => continue,
            Ok(fragments) => fragments,
            Err(_) => {
                plan.staying.push(StayingCall {
                    call_folder,
                    reason: FragmentsStay::Unreadable,
                });
                continue;
            }
        };
        match verified_video_copy(&folder) {
            Ok(copy) => plan.calls.push(PlannedCall {
                call_folder,
                copy,
                fragments,
            }),
            Err(reason) => plan.staying.push(StayingCall {
                call_folder,
                reason,
            }),
        }
    }
    Ok(plan)
}

/// Deletes the fragments of each call `plan` lists, and nothing else. Each folder is checked
/// again under its locks: it must still qualify by the same record, and hold the segment
/// folders, files and bytes the plan measured.
///
/// # Errors
///
/// `UnreadableRecord` for a plan of another version.
pub fn delete_planned_fragments(
    plan: &FragmentsPlan,
) -> Result<Vec<(String, PlannedDelete)>, DesktopJobError> {
    if plan.schema_version != PLAN_SCHEMA_VERSION {
        return Err(DesktopJobError::UnreadableRecord {
            path: plan.calls_dir.clone(),
            detail: format!(
                "the fragment plan is version {}; this build reads version {PLAN_SCHEMA_VERSION}",
                plan.schema_version
            ),
        });
    }
    Ok(plan
        .calls
        .iter()
        .map(|call| {
            let folder = plan.calls_dir.join(&call.call_folder);
            (call.call_folder.clone(), delete_call(&folder, call))
        })
        .collect())
}

fn delete_call(folder: &Path, call: &PlannedCall) -> PlannedDelete {
    if !is_real_folder(folder) {
        return PlannedDelete::NoLongerQualifies {
            reason: FragmentsStay::Unreadable,
        };
    }
    let held = match HeldFolder::try_take(folder) {
        Ok(Some(held)) => held,
        Ok(None) => return PlannedDelete::Busy,
        Err(_) => {
            return PlannedDelete::Refused {
                kind: "fragments.folder_hold_failed",
            };
        }
    };
    let _archive_lock = match ArchiveLock::take(folder) {
        Ok(lock) => lock,
        Err(lifefs_media_archive::ArchiveError::Busy) => return PlannedDelete::Busy,
        Err(error) => {
            return PlannedDelete::Refused {
                kind: error.log_fields().error_kind,
            };
        }
    };
    match verified_video_copy(held.folder()) {
        Ok(copy) if copy == call.copy => {}
        Ok(_other_copy) => {
            return PlannedDelete::NoLongerQualifies {
                reason: FragmentsStay::NoVerifiedCopy,
            };
        }
        Err(reason) => return PlannedDelete::NoLongerQualifies { reason },
    }
    match purge_purged_call_fragments(held.folder(), &call.fragments, Timestamp::now()) {
        Ok(freed) => PlannedDelete::Deleted { freed },
        Err(refusal) => PlannedDelete::Refused {
            kind: refusal.kind(),
        },
    }
}

/// The real folders directly in `calls_dir`, by name. A link, a file or a name that is not
/// UTF-8 is no call folder.
fn call_folders(calls_dir: &Path) -> Result<Vec<(String, PathBuf)>, DesktopJobError> {
    let read_error = |source| DesktopJobError::ReadFile {
        path: calls_dir.to_path_buf(),
        source,
    };
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(calls_dir).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        let is_folder = entry.file_type().map_err(read_error)?.is_dir();
        if let (true, Ok(name)) = (is_folder, entry.file_name().into_string()) {
            folders.push((name, entry.path()));
        }
    }
    folders.sort();
    Ok(folders)
}

fn is_real_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The record that proves a verified Drive copy of the folder's gone `call.mp4`, or why the
/// fragments stay.
fn verified_video_copy(folder: &Path) -> Result<VerifiedVideoCopy, FragmentsStay> {
    match std::fs::symlink_metadata(folder.join(OUTPUT_FILE_NAME)) {
        Ok(_) => return Err(FragmentsStay::CallFileOnMac),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(FragmentsStay::Unreadable),
    }
    if is_purged_already(folder) {
        return Err(FragmentsStay::KeptByPurge);
    }
    if PurgeRecord::read(folder).is_some() {
        return receipt_proves_video(folder).map(|()| VerifiedVideoCopy::ArchiveReceipt);
    }
    match mc_video_copy(folder, OUTPUT_FILE_NAME) {
        McVideoCopy::Verified => Ok(VerifiedVideoCopy::McDriveRecord),
        McVideoCopy::NoRecord | McVideoCopy::NotDeleted => Err(FragmentsStay::NotPurged),
        McVideoCopy::NoVerifiedVideo => Err(FragmentsStay::NoVerifiedCopy),
        McVideoCopy::Unreadable => Err(FragmentsStay::Unreadable),
    }
}

/// Whether the archive receipt names `call.mp4` in its own form with the media manifest's size
/// and SHA-256.
fn receipt_proves_video(folder: &Path) -> Result<(), FragmentsStay> {
    let unreadable = |_| FragmentsStay::Unreadable;
    let manifest = saved_record::<MediaManifest>(folder, MANIFEST_FILE_NAME)
        .map_err(unreadable)?
        .ok_or(FragmentsStay::NoVerifiedCopy)?;
    let receipt = saved_record::<ArchiveReceipt>(folder, RECEIPT_FILE_NAME)
        .map_err(unreadable)?
        .ok_or(FragmentsStay::NoVerifiedCopy)?;
    let video = manifest
        .files
        .iter()
        .find(|file| file.relative_path.as_str() == OUTPUT_FILE_NAME)
        .ok_or(FragmentsStay::NoVerifiedCopy)?;
    let is_verified = receipt.files.iter().any(|archived| {
        archived.relative_path == video.relative_path
            && archived.bytes == video.bytes
            && archived.sha256 == video.sha256
            && archived.drive_form == DriveForm::Original
    });
    if is_verified {
        Ok(())
    } else {
        Err(FragmentsStay::NoVerifiedCopy)
    }
}
