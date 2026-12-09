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
//! byte count, what it would delete, and deletes nothing. It reads local records only. A receipt
//! says what Drive held on the day of the archive, not today: the owner may have trashed the
//! copy since. So [`delete_planned_fragments`] asks Drive, under the folder's locks, that it
//! holds the manifest's `call.mp4` now, before it deletes exactly the plan. A folder that no
//! longer qualifies, whose `call.mp4` Drive no longer holds, or that holds other fragments than
//! the plan measured, keeps every file. The plan is a file anyone with the owner's rights can
//! edit, so the delete run takes the calls folder from its caller, not from the plan, and acts
//! only on a real folder directly in it.

mod mc_drive_record;

use std::path::{Path, PathBuf};

use call_finalize::{
    CallFilePlacement, HeldFolder, HeldFragments, OUTPUT_FILE_NAME, held_fragments,
    is_purged_already, purge_purged_call_fragments,
};
use jiff::Timestamp;
use lifefs_core::{CallFolderName, FragmentsKept, MediaManifest};
use lifefs_media_archive::{
    ArchiveError, ArchiveLock, ArchiveReceipt, DriveError, DriveForm, PurgeRecord,
};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::purge_gate::{ArchiveCheck, PurgeRefusal};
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
    /// The receipt named a verified copy, and Drive no longer holds `call.mp4` with the
    /// manifest's size and SHA-256: it is gone, in the trash or differs.
    DriveCopyGone,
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
    /// The call folder's name, the call's id on this Mac. One path component, by its type.
    pub call_folder: CallFolderName,
    pub fragments: HeldFragments,
}

/// A call folder with fragments that the plan leaves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StayingCall {
    pub call_folder: CallFolderName,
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
    /// The name is no real folder directly in the calls folder, as a symlink; nothing went.
    OutsideCallsFolder,
    /// The folder's job, the app or a capture holds it; nothing went.
    Busy,
    /// The folder changed since the plan, a delete failed, or Drive could not be asked. `kind`
    /// is the `error.kind`.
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
    let copy = verified_call_file(folder)?;
    match held_fragments(folder, Some(&copy.manifest)) {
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

/// The media manifest whose `call.mp4` the archive receipt verified, with that receipt, or why
/// the fragments stay.
fn verified_call_file(folder: &Path) -> Result<ReceiptCopy, FragmentsStay> {
    match verified_video_copy(folder)? {
        ProvenCopy::ArchiveReceipt(copy) => Ok(copy),
        ProvenCopy::McDriveRecord => Err(FragmentsStay::PlacementUnrecorded),
    }
}

/// Deletes the fragments of each call `plan` lists, and nothing else. Each folder is checked
/// again under its locks: it must still qualify by the archive receipt, Drive must hold the
/// manifest's `call.mp4` now (`drive` asks it), and the folder must hold the segment folders,
/// files and bytes the plan measured, with the same folders to keep.
///
/// `calls_dir` is the app's calls folder, as the caller knows it; it must be the folder the plan
/// was made in.
///
/// # Errors
///
/// `UnreadableRecord` for a plan of another version or of another calls folder; `ReadFile` when
/// `calls_dir` does not resolve.
pub async fn delete_planned_fragments(
    plan: &FragmentsPlan,
    calls_dir: &Path,
    drive: &ArchiveCheck,
) -> Result<Vec<(CallFolderName, PlannedDelete)>, DesktopJobError> {
    let calls_dir = resolved_calls_dir(calls_dir)?;
    if resolved_calls_dir(&plan.calls_dir).ok().as_ref() != Some(&calls_dir) {
        return Err(DesktopJobError::UnreadableRecord {
            path: plan.calls_dir.clone(),
            detail: format!(
                "the fragment plan is of another calls folder than {}",
                calls_dir.display()
            ),
        });
    }
    if plan.schema_version != PLAN_SCHEMA_VERSION {
        return Err(DesktopJobError::UnreadableRecord {
            path: plan.calls_dir.clone(),
            detail: format!(
                "the fragment plan is version {}; this build reads version {PLAN_SCHEMA_VERSION}",
                plan.schema_version
            ),
        });
    }
    let mut outcomes = Vec::with_capacity(plan.calls.len());
    for call in &plan.calls {
        let outcome = match call_folder_in(&calls_dir, &call.call_folder) {
            Some(folder) => delete_call(&folder, call, drive).await,
            None => PlannedDelete::OutsideCallsFolder,
        };
        outcomes.push((call.call_folder.clone(), outcome));
    }
    Ok(outcomes)
}

/// `calls_dir` with every link and `..` resolved.
fn resolved_calls_dir(calls_dir: &Path) -> Result<PathBuf, DesktopJobError> {
    std::fs::canonicalize(calls_dir).map_err(|source| DesktopJobError::ReadFile {
        path: calls_dir.to_path_buf(),
        source,
    })
}

/// The call folder `name` in the resolved `calls_dir`, when it is a real folder there, not a
/// link: its resolved path's parent is `calls_dir`.
fn call_folder_in(calls_dir: &Path, name: &CallFolderName) -> Option<PathBuf> {
    let folder = calls_dir.join(name.as_str());
    let is_inside = std::fs::canonicalize(&folder)
        .is_ok_and(|resolved| resolved.parent() == Some(calls_dir) && resolved == folder);
    (is_inside && is_real_folder(&folder)).then_some(folder)
}

async fn delete_call(folder: &Path, call: &PlannedCall, drive: &ArchiveCheck) -> PlannedDelete {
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
    let copy = match verified_call_file(held.folder()) {
        Ok(copy) => copy,
        Err(reason) => return PlannedDelete::NoLongerQualifies { reason },
    };
    if let Some(kept) = refuse_without_drive_copy(held.folder(), &copy, drive).await {
        return kept;
    }
    match purge_purged_call_fragments(
        held.folder(),
        &copy.manifest,
        &call.fragments,
        Timestamp::now(),
    ) {
        Ok(freed) => PlannedDelete::Deleted { freed },
        Err(refusal) => PlannedDelete::Refused {
            kind: refusal.kind(),
        },
    }
}

/// Asks Drive that it holds the manifest's `call.mp4` now, in the receipt's folder and account,
/// with the manifest's size and SHA-256. Only the video is asked for: the fragments hold video
/// frames alone, so a trashed stem copy does not keep them. `None` when Drive holds it; else
/// what the run does with the folder, which keeps every fragment.
async fn refuse_without_drive_copy(
    folder: &Path,
    copy: &ReceiptCopy,
    drive: &ArchiveCheck,
) -> Option<PlannedDelete> {
    let Some(video) = copy
        .manifest
        .files
        .iter()
        .find(|file| file.relative_path.as_str() == OUTPUT_FILE_NAME)
    else {
        return Some(PlannedDelete::NoLongerQualifies {
            reason: FragmentsStay::NoVerifiedCopy,
        });
    };
    let video_only = MediaManifest {
        files: vec![video.clone()],
        duration_ms: copy.manifest.duration_ms,
        video: copy.manifest.video,
    };
    let checked = drive
        .verify(
            folder,
            &video_only,
            &copy.receipt.drive_folder_id,
            copy.receipt.drive_account.as_ref(),
        )
        .await;
    match checked {
        Ok(()) => None,
        Err(refusal) => Some(drive_refusal_outcome(&refusal)),
    }
}

/// A Drive that answers that the copy is gone, trashed or different makes the folder no longer
/// qualify. Any other refusal, as a network fault or a sign-in with no Drive access, says
/// nothing of the copy: the run keeps the folder as refused, and a later run may delete.
fn drive_refusal_outcome(refusal: &PurgeRefusal) -> PlannedDelete {
    match refusal {
        PurgeRefusal::Drive(
            ArchiveError::Drive(DriveError::NotFound { .. } | DriveError::Trashed)
            | ArchiveError::VerificationFailed { .. }
            | ArchiveError::ReceiptIncomplete,
        )
        | PurgeRefusal::OtherDriveFolder => PlannedDelete::NoLongerQualifies {
            reason: FragmentsStay::DriveCopyGone,
        },
        PurgeRefusal::Drive(_)
        | PurgeRefusal::Grant(_)
        | PurgeRefusal::CopyLanded
        | PurgeRefusal::JobNotDone
        | PurgeRefusal::SpeakersWaiting
        | PurgeRefusal::Job(_) => PlannedDelete::Refused {
            kind: refusal.kind(),
        },
    }
}

/// The real folders directly in `calls_dir`, by name. A link, a file, or a name that is not
/// UTF-8 or not one valid folder name, is no call folder.
fn call_folders(calls_dir: &Path) -> Result<Vec<(CallFolderName, PathBuf)>, DesktopJobError> {
    let read_error = |source| DesktopJobError::ReadFile {
        path: calls_dir.to_path_buf(),
        source,
    };
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(calls_dir).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        let is_folder = entry.file_type().map_err(read_error)?.is_dir();
        let name = entry
            .file_name()
            .into_string()
            .ok()
            .and_then(|name| CallFolderName::parse(&name).ok());
        if let (true, Some(name)) = (is_folder, name) {
            folders.push((name, entry.path()));
        }
    }
    folders.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
    Ok(folders)
}

fn is_real_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The record that proves a verified Drive copy of a folder's gone `call.mp4`.
enum ProvenCopy {
    /// lifefs's purge record and archive receipt, with the media manifest whose `call.mp4` the
    /// receipt verified.
    ArchiveReceipt(ReceiptCopy),
    McDriveRecord,
}

/// The media manifest, and the archive receipt that names its `call.mp4` with its size and
/// SHA-256 in the Drive folder Drive is asked about.
struct ReceiptCopy {
    manifest: MediaManifest,
    receipt: ArchiveReceipt,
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

/// The media manifest and receipt, when the receipt names the manifest's `call.mp4` in its own
/// form with the manifest's size and SHA-256.
fn receipt_proves_video(folder: &Path) -> Result<ReceiptCopy, FragmentsStay> {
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
        Ok(ReceiptCopy { manifest, receipt })
    } else {
        Err(FragmentsStay::NoVerifiedCopy)
    }
}
