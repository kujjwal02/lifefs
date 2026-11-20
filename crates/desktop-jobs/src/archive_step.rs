//! The archive step: a verified copy of the finalized files in Google Drive. It deletes no local
//! file; the purge is another module's step and needs this step's line first.
//!
//! The server decides whether the step runs: it answers the token request with "archive off"
//! while the setting `media.archive_enabled` is off.

use lifefs_core::{CallAudioLine, MediaManifest};
use lifefs_media_archive::{ArchiveError, ArchiveReceipt, DriveClient, archive_call};
use lifefs_outbox::Outbox;

use crate::drive_grant::{DriveGrant, DriveGrantClient};
use crate::error::DesktopJobError;
use crate::queue::{ClaimedJob, DesktopJobQueue};
use crate::stems::CaptureSpan;
use crate::step_record::{save_record, saved_record};
use crate::transcribe::enqueue_line;

/// What Drive holds of the call, as `archive_call` returned it.
const RECEIPT_FILE_NAME: &str = "archive-receipt.json";

/// Archives the finalized call once and writes the `MediaArchived` line. With the archive off
/// it does nothing. A folder that holds the receipt is not uploaded again.
///
/// The receipt is kept twice: in the call folder, so a run that starts over skips the upload,
/// and in the queue file, so a restore can read it after the purge emptied the folder.
///
/// # Errors
///
/// Returns `DriveGrant` or `DriveNeedsConsent` when the server gives no token, `Archive` when
/// an upload or its check fails, `ArchiveRuntime`, `WriteFile` or `Queue` for the receipt, or
/// `Outbox`.
pub(crate) fn archive_finalized_call(
    job: &ClaimedJob,
    manifest: &MediaManifest,
    grants: &DriveGrantClient,
    queue: &DesktopJobQueue,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<(), DesktopJobError> {
    let receipt =
        if let Some(receipt) = saved_record::<ArchiveReceipt>(&job.folder, RECEIPT_FILE_NAME) {
            receipt
        } else {
            // The host is a sync process; this step is its one async call.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(DesktopJobError::ArchiveRuntime)?;
            let Some(receipt) = runtime.block_on(upload_call(job, manifest, grants))? else {
                return Ok(());
            };
            save_record(&job.folder, RECEIPT_FILE_NAME, &receipt)?;
            receipt
        };
    queue.save_archive_receipt(&job.call_key, &receipt)?;
    let line = CallAudioLine::MediaArchived {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
        drive_folder_id: receipt.drive_folder_id,
    };
    enqueue_line(outbox, &line, capture.ended_at)
}

/// The verified receipt, or `None` when the archive setting is off. The access token lives in
/// this call's memory only.
async fn upload_call(
    job: &ClaimedJob,
    manifest: &MediaManifest,
    grants: &DriveGrantClient,
) -> Result<Option<ArchiveReceipt>, DesktopJobError> {
    match grants.request().await? {
        DriveGrant::ArchiveOff => Ok(None),
        DriveGrant::NeedsConsent { reason } => Err(DesktopJobError::DriveNeedsConsent { reason }),
        DriveGrant::Granted {
            access_token,
            root_folder,
        } => {
            let drive = DriveClient::with_access_token(access_token, root_folder)
                .map_err(ArchiveError::Drive)?;
            Ok(Some(archive_call(&job.folder, manifest, &drive).await?))
        }
    }
}
