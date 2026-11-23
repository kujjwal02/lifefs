//! The archive step: a verified copy of the finalized files in Google Drive. It deletes no local
//! file; the purge is another module's step and needs this step's line first.
//!
//! The server decides whether the step runs: it answers the token request with "archive off"
//! while the setting `media.archive_enabled` is off.

use call_finalize::HeldFolder;
use lifefs_core::{CallAudioLine, CaptureEnd, MediaManifest};
use lifefs_media_archive::{ArchiveReceipt, archive_call};
use lifefs_outbox::Outbox;

use crate::drive_grant::{DriveAccess, DriveGrantClient};
use crate::error::DesktopJobError;
use crate::live_call::is_call_recording;
use crate::queue::ClaimedJob;
use crate::stems::CaptureSpan;
use crate::step_record::{RECEIPT_FILE_NAME, save_record, saved_record};
use crate::transcribe::enqueue_line;

/// Archives the finalized call once and writes the `MediaArchived` line. With the archive off
/// it does nothing. A folder that holds the receipt is not uploaded again.
///
/// The receipt is kept in the call folder, so a run that starts over skips the upload. The
/// media purge leaves it there, so a restore can read it after the media is gone.
///
/// # Errors
///
/// Returns `DriveGrant` or `DriveNeedsConsent` when the server gives no token, `Archive` when
/// an upload or its check fails, `ArchiveRuntime`, `UnreadableRecord`, or `WriteFile` for the
/// receipt, or `Outbox`. Returns `CutAfterFinalize` when a Stop's cut changed the media after
/// the mux. Returns `LiveCallHold` while a call records and an upload is due, and
/// `LiveCallProbe` when that cannot be told.
pub(crate) fn archive_finalized_call(
    job: &ClaimedJob,
    held: &HeldFolder,
    manifest: &MediaManifest,
    grants: &DriveGrantClient,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<(), DesktopJobError> {
    let receipt =
        if let Some(receipt) = saved_record::<ArchiveReceipt>(&job.folder, RECEIPT_FILE_NAME)? {
            receipt
        } else {
            // The host is a sync process; this step is its one async call.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(DesktopJobError::ArchiveRuntime)?;
            let Some(receipt) = runtime.block_on(upload_call(job, held, manifest, grants))? else {
                return Ok(());
            };
            save_record(&job.folder, RECEIPT_FILE_NAME, &receipt)?;
            receipt
        };
    let line = CallAudioLine::MediaArchived {
        call_key: job.call_key.clone(),
        at: CaptureEnd::of_last_sample(capture.ended_at),
        drive_folder_id: receipt.drive_folder_id.to_string(),
    };
    enqueue_line(outbox, &line, capture.ended_at)
}

/// The verified receipt, or `None` when the archive setting is off. The access token lives in
/// this call's memory only.
async fn upload_call(
    job: &ClaimedJob,
    held: &HeldFolder,
    manifest: &MediaManifest,
    grants: &DriveGrantClient,
) -> Result<Option<ArchiveReceipt>, DesktopJobError> {
    match grants.drive().await? {
        DriveAccess::ArchiveOff => Ok(None),
        DriveAccess::NeedsConsent { reason } => Err(DesktopJobError::DriveNeedsConsent { reason }),
        DriveAccess::Granted(drive) => {
            if call_finalize::has_media_newer_than_call_file(held) {
                return Err(DesktopJobError::CutAfterFinalize);
            }
            hold_for_live_call(job)?;
            Ok(Some(archive_call(&job.folder, manifest, &drive).await?))
        }
    }
}

/// `LiveCallHold` while a capture records in any call folder beside the job's. Only an upload
/// waits: a job with the archive off or a saved receipt has nothing to send.
fn hold_for_live_call(job: &ClaimedJob) -> Result<(), DesktopJobError> {
    // Every call folder sits in the one calls folder the app gives the capture.
    let calls_dir = job.folder.parent().unwrap_or(&job.folder);
    if is_call_recording(calls_dir)? {
        Err(DesktopJobError::LiveCallHold)
    } else {
        Ok(())
    }
}
