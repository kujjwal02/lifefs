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
//! kept on purpose (decision 126). In a qualifying folder, only the segment folders `call.mp4`
//! held every frame of go, by the finalize record and the media manifest. A segment folder it
//! did not fully hold has no verified Drive copy and stays, as the media purge keeps it: a
//! segment recorded after the last finalize, or one the mux skipped. An mc folder has no media
//! manifest to say what `call.mp4` held, so all of its fragments stay.
//!
//! The pass has two runs. [`plan_purged_fragments`] is the dry run: it lists, by call folder and
//! byte count, what it would delete, and deletes nothing. [`delete_planned_fragments`] takes that
//! plan and deletes exactly it: a folder that no longer qualifies, or holds other fragments than
//! the plan measured, keeps every file.

mod mc_drive_record;

use std::path::{Path, PathBuf};

use call_finalize::{
    CallFilePlacement, HeldFolder, HeldFragments, OUTPUT_FILE_NAME, held_fragments,
    is_purged_already, purge_purged_call_fragments,
};
use jiff::Timestamp;
use lifefs_core::{FragmentsKept, MediaManifest};
use lifefs_media_archive::{ArchiveLock, ArchiveReceipt, DriveForm, PurgeRecord};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::step_record::{MANIFEST_FILE_NAME, RECEIPT_FILE_NAME, saved_record};
use mc_drive_record::{McVideoCopy, mc_video_copy};

/// Raised when the plan's layout changes; a delete run refuses a plan of another version.
const PLAN_SCHEMA_VERSION: u32 = 3;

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
    /// Drive holds a verified copy of `call.mp4`, and no segment folder is one it held every
    /// frame of.
    NotInCallFile,
    /// Drive holds a verified copy of `call.mp4`, and the finalize record and media manifest
    /// cannot say which segment folders it held, for the reason the release pass gives.
    PlacementUntold(FragmentsKept),
    /// meeting-capture's `drive.json` proves the Drive copy, and no media manifest says which
    /// segments `call.mp4` held.
    PlacementUnrecorded,
    /// A record or a segment folder could not be read, or a segment folder holds a link or a
    /// folder.
    Unreadable,
}

/// One call folder the delete run empties of fragments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCall {
    /// The call folder's name, the call's id on this Mac.
    pub call_folder: String,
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
        match held_fragments(&folder, None) {
            Ok(fragments) if fragments.kept_unplaced_segments.is_empty() => continue,
            Ok(_fragments) => {}
            Err(_) => {
                plan.staying.push(StayingCall {
                    call_folder,
                    reason: FragmentsStay::Unreadable,
                });
                continue;
            }
        }
        match planned_fragments(&folder) {
            Ok(fragments) => plan.calls.push(PlannedCall {
                call_folder,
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

/// The segment folders of `folder` the delete run removes, or why every folder stays.
fn planned_fragments(folder: &Path) -> Result<HeldFragments, FragmentsStay> {
    let manifest = verified_call_file(folder)?;
    match held_fragments(folder, Some(&manifest)) {
        Ok(fragments) if fragments.segments.is_empty() => match fragments.placement {
            CallFilePlacement::Untold { reason } => Err(FragmentsStay::PlacementUntold(reason)),
            CallFilePlacement::Told | CallFilePlacement::NotChecked => {
                Err(FragmentsStay::NotInCallFile)
            }
        },
        Ok(fragments) => Ok(fragments),
        Err(_) => Err(FragmentsStay::Unreadable),
    }
}

/// The media manifest whose `call.mp4` Drive holds a verified copy of, or why the fragments stay.
fn verified_call_file(folder: &Path) -> Result<MediaManifest, FragmentsStay> {
    match verified_video_copy(folder)? {
        ProvenCopy::ArchiveReceipt(manifest) => Ok(manifest),
        ProvenCopy::McDriveRecord => Err(FragmentsStay::PlacementUnrecorded),
    }
}

/// Deletes the fragments of each call `plan` lists, and nothing else. Each folder is checked
/// again under its locks: it must still qualify by the archive receipt, and hold the segment
/// folders, files and bytes the plan measured, with the same folders to keep.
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
    let manifest = match verified_call_file(held.folder()) {
        Ok(manifest) => manifest,
        Err(reason) => return PlannedDelete::NoLongerQualifies { reason },
    };
    match purge_purged_call_fragments(held.folder(), &manifest, &call.fragments, Timestamp::now()) {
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

/// The record that proves a verified Drive copy of a folder's gone `call.mp4`.
enum ProvenCopy {
    /// lifefs's purge record and archive receipt, with the media manifest whose `call.mp4` the
    /// receipt verified.
    ArchiveReceipt(MediaManifest),
    McDriveRecord,
}

/// The record that proves a verified Drive copy of the folder's gone `call.mp4`, or why the
/// fragments stay.
fn verified_video_copy(folder: &Path) -> Result<ProvenCopy, FragmentsStay> {
    match std::fs::symlink_metadata(folder.join(OUTPUT_FILE_NAME)) {
        Ok(_) => return Err(FragmentsStay::CallFileOnMac),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(FragmentsStay::Unreadable),
    }
    if is_purged_already(folder) {
        return Err(FragmentsStay::KeptByPurge);
    }
    if PurgeRecord::read(folder).is_some() {
        return receipt_proves_video(folder).map(ProvenCopy::ArchiveReceipt);
    }
    match mc_video_copy(folder, OUTPUT_FILE_NAME) {
        McVideoCopy::Verified => Ok(ProvenCopy::McDriveRecord),
        McVideoCopy::NoRecord | McVideoCopy::NotDeleted => Err(FragmentsStay::NotPurged),
        McVideoCopy::NoVerifiedVideo => Err(FragmentsStay::NoVerifiedCopy),
        McVideoCopy::Unreadable => Err(FragmentsStay::Unreadable),
    }
}

/// The media manifest, when the archive receipt names its `call.mp4` in its own form with the
/// manifest's size and SHA-256.
fn receipt_proves_video(folder: &Path) -> Result<MediaManifest, FragmentsStay> {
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
        Ok(manifest)
    } else {
        Err(FragmentsStay::NoVerifiedCopy)
    }
}
