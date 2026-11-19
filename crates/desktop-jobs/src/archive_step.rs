//! The archive step: a verified copy of the finalized files in Google Drive. It deletes no local
//! file; the purge is another module's step and needs this step's line first.

use lifefs_core::{CallAudioLine, MediaManifest};
use lifefs_media_archive::{ArchiveReceipt, DriveClient, archive_call};
use lifefs_outbox::Outbox;

use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::stems::CaptureSpan;
use crate::step_record::{save_record, saved_record};
use crate::transcribe::enqueue_line;

/// What Drive holds of the call, as `archive_call` returned it.
const RECEIPT_FILE_NAME: &str = "archive-receipt.json";

/// Whether the host copies finalized calls to Drive. The owner turns it on with the setting
/// `media.archive_enabled`.
pub enum MediaArchive {
    Off,
    On(DriveClient),
}

/// Archives the finalized call once and writes the `MediaArchived` line. With the archive off
/// it does nothing. A folder that holds the receipt is not uploaded again.
///
/// # Errors
///
/// Returns `Archive` when an upload or its check fails, `ArchiveRuntime`, `WriteFile` for the
/// receipt, or `Outbox`.
pub(crate) fn archive_finalized_call(
    job: &ClaimedJob,
    manifest: &MediaManifest,
    archive: &MediaArchive,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<(), DesktopJobError> {
    let drive = match archive {
        MediaArchive::Off => return Ok(()),
        MediaArchive::On(drive) => drive,
    };
    let receipt = match saved_record::<ArchiveReceipt>(&job.folder, RECEIPT_FILE_NAME) {
        Some(receipt) => receipt,
        None => {
            // The host is a sync process; this step is its one async call.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(DesktopJobError::ArchiveRuntime)?;
            let receipt = runtime.block_on(archive_call(&job.folder, manifest, drive))?;
            save_record(&job.folder, RECEIPT_FILE_NAME, &receipt)?;
            receipt
        }
    };
    let line = CallAudioLine::MediaArchived {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
        drive_folder_id: receipt.drive_folder_id,
    };
    enqueue_line(outbox, &line, capture.ended_at)
}
