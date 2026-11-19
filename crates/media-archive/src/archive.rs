//! Upload of one finalized call folder.

use std::path::Path;

use lifefs_core::MediaManifest;

use crate::drive::DriveClient;
use crate::error::ArchiveError;
use crate::receipt::ArchiveReceipt;

/// Uploads every file of `manifest` from `folder` into one Drive folder, and checks the size and
/// SHA-256 that Drive reports for each against the manifest. Local files are only read.
///
/// # Errors
/// [`ArchiveError`] when a local file differs from the manifest, Drive refuses a request, or a
/// copy at Drive differs from the manifest. No receipt means the archive is not verified.
pub async fn archive_call(
    folder: &Path,
    manifest: &MediaManifest,
    drive: &DriveClient,
) -> Result<ArchiveReceipt, ArchiveError> {
    let _ = (folder, manifest, drive);
    todo!("archive body lands in the next commit")
}
