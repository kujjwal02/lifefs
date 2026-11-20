//! What the app's media purge asks of the job side before it deletes a call folder's media:
//! that Drive holds the archive today, and that no job of the folder can run again. The purge
//! owns the deletes; this module owns the receipt, the Drive grant and the queue row.

use std::path::Path;

use lifefs_core::MediaManifest;
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{ArchiveError, ArchiveReceipt, DriveClient, verify_call};
use rusqlite::TransactionBehavior;

use crate::drive_grant::{DriveGrant, DriveGrantClient};
use crate::error::DesktopJobError;
use crate::job::{DesktopJob, DesktopJobEvent};
use crate::job_transitions::step;
use crate::queue::{DesktopJobQueue, parse_state, write_state};
use crate::speaker_models::{SpeakerStep, SpeakerStepSkip};
use crate::step_record::{RECEIPT_FILE_NAME, saved_record};

/// Why the purge must keep a folder's media.
#[derive(Debug, thiserror::Error)]
pub enum PurgeRefusal {
    #[error("the call folder holds no archive receipt")]
    NoReceipt,
    #[error("the folder's receipt names another Drive folder than the server's record")]
    OtherDriveFolder,
    #[error("the archive setting is off, so Drive cannot be checked")]
    ArchiveOff,
    #[error("the Google sign-in gives no Drive access")]
    DriveNeedsConsent,
    #[error("Drive does not hold the archive as the receipt says: {0}")]
    Drive(#[source] ArchiveError),
    /// The folder's job is not done, so a run could write records after the purge.
    #[error("the folder's job has not finished")]
    JobNotDone,
    #[error(transparent)]
    Job(#[from] DesktopJobError),
}

impl PurgeRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::NoReceipt => "media_purge.no_receipt",
            Self::OtherDriveFolder => "media_purge.other_drive_folder",
            Self::ArchiveOff => "media_purge.archive_off",
            Self::DriveNeedsConsent => "media_purge.drive_needs_consent",
            Self::Drive(error) => error.log_fields().error_kind,
            Self::JobNotDone => "media_purge.job_not_done",
            Self::Job(error) => error.kind(),
        }
    }
}

/// Checks the archive of a call folder against Drive, for the purge.
#[derive(Debug, Clone)]
pub struct ArchiveCheck {
    grants: DriveGrantClient,
}

impl ArchiveCheck {
    /// `server` is the lifefs server's base URL. No request is sent here.
    ///
    /// # Errors
    ///
    /// Returns `ServerUrl` when `server` is not a URL.
    pub fn new(server: &str, device_token: DeviceTokenFile) -> Result<Self, DesktopJobError> {
        Ok(Self {
            grants: DriveGrantClient::new(server, device_token)?,
        })
    }

    /// Checks that Drive holds every file of `manifest` now, in `drive_folder_id`, by the
    /// receipt the archive step left in `folder`.
    ///
    /// # Errors
    ///
    /// Returns the `PurgeRefusal` that keeps the media.
    pub async fn verify(
        &self,
        folder: &Path,
        manifest: &MediaManifest,
        drive_folder_id: &str,
    ) -> Result<(), PurgeRefusal> {
        let receipt: ArchiveReceipt =
            saved_record(folder, RECEIPT_FILE_NAME)?.ok_or(PurgeRefusal::NoReceipt)?;
        if receipt.drive_folder_id != drive_folder_id {
            return Err(PurgeRefusal::OtherDriveFolder);
        }
        let drive = match self.grants.request().await? {
            DriveGrant::ArchiveOff => return Err(PurgeRefusal::ArchiveOff),
            DriveGrant::NeedsConsent { .. } => return Err(PurgeRefusal::DriveNeedsConsent),
            DriveGrant::Granted {
                access_token,
                root_folder,
            } => DriveClient::with_access_token(access_token, root_folder)
                .map_err(|error| PurgeRefusal::Drive(ArchiveError::Drive(error)))?,
        };
        verify_call(manifest, &receipt, &drive)
            .await
            .map_err(PurgeRefusal::Drive)
    }
}

impl DesktopJobQueue {
    /// Closes the job of `folder` for the purge, in one transaction: a done job whose diarise
    /// step waits for its models is marked media gone, so no run starts after the delete. A
    /// folder with no job passes.
    ///
    /// # Errors
    ///
    /// Returns `JobNotDone` when the job is in any state but done, `Job` with
    /// `UnreadableState` when a newer build wrote it, or the database error.
    pub fn close_for_purge(&self, folder: &Path) -> Result<(), PurgeRefusal> {
        let mut connection = self.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(DesktopJobError::from)?;
        // Paths compare by component, as `requeue_failed` does, so a trailing slash still
        // finds the row.
        let stored: Vec<(i64, String, String)> = transaction
            .prepare("SELECT id, folder, state FROM call_media_jobs")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect()
            })
            .map_err(DesktopJobError::from)?;
        let Some((job_id, _, state_text)) = stored
            .into_iter()
            .find(|(_, stored_folder, _)| Path::new(stored_folder) == folder)
        else {
            return Ok(());
        };
        let state = parse_state(job_id, &state_text)?;
        match &state {
            DesktopJob::Done {
                speakers:
                    SpeakerStep::Skipped {
                        reason: SpeakerStepSkip::ModelsNotInstalled,
                    },
            } => {
                let next = step(&state, DesktopJobEvent::SpeakerMediaGone)
                    .map_err(DesktopJobError::from)?;
                write_state(&transaction, job_id, &next)?;
            }
            DesktopJob::Done {
                speakers:
                    SpeakerStep::Diarized
                    | SpeakerStep::Skipped {
                        reason: SpeakerStepSkip::MediaGone,
                    },
            } => {}
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Failed { .. } => return Err(PurgeRefusal::JobNotDone),
        }
        transaction.commit().map_err(DesktopJobError::from)?;
        Ok(())
    }
}
