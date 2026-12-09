//! The record that proves a verified Drive copy of a call's gone `call.mp4`.

use std::path::Path;

use call_finalize::{OUTPUT_FILE_NAME, is_purged_already};
use lifefs_core::MediaManifest;
use lifefs_media_archive::{ArchiveReceipt, DriveForm, PurgeRecord};

use super::FragmentsStay;
use super::mc_drive_record::{McVideoCopy, mc_video_copy};
use crate::step_record::{MANIFEST_FILE_NAME, RECEIPT_FILE_NAME, saved_record};

/// The record that proves a verified Drive copy of a folder's gone `call.mp4`.
pub(super) enum ProvenCopy {
    /// lifefs's purge record and archive receipt, with the media manifest whose `call.mp4` the
    /// receipt verified.
    ArchiveReceipt(ReceiptCopy),
    McDriveRecord,
}

/// The media manifest, and the archive receipt that names its `call.mp4` with its size and
/// SHA-256 in the Drive folder Drive is asked about.
pub(super) struct ReceiptCopy {
    pub(super) manifest: MediaManifest,
    pub(super) receipt: ArchiveReceipt,
}

/// The record that proves a verified Drive copy of the folder's gone `call.mp4`, or why the
/// fragments stay.
pub(super) fn verified_video_copy(folder: &Path) -> Result<ProvenCopy, FragmentsStay> {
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
