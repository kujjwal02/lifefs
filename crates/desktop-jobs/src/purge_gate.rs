//! What the app's media purge asks of the job side before it deletes a call folder's media:
//! that Drive holds the archive today, and that no job of the folder can run again. The purge
//! owns the deletes; this module owns the receipt, the Drive grant and the queue row.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::CallKey;
use lifefs_core::MediaManifest;
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{
    ArchiveError, ArchiveReceipt, DriveClient, rebuild_receipt, verify_call,
};
use rusqlite::{TransactionBehavior, params};
use tokio::sync::OnceCell;

use crate::drive_grant::{DriveAccess, DriveGrantClient};
use crate::error::DesktopJobError;
use crate::job::{DesktopJob, DesktopJobEvent, DesktopJobId};
use crate::job_transitions::step;
use crate::queue::{DesktopJobQueue, parse_state, state_json, write_state};
use crate::speaker_models::{SpeakerStep, SpeakerStepSkip};
use crate::step_record::{RECEIPT_FILE_NAME, save_record, saved_record};

/// Why the purge must keep a folder's media.
#[derive(Debug, thiserror::Error)]
pub enum PurgeRefusal {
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
            Self::OtherDriveFolder => "media_purge.other_drive_folder",
            Self::ArchiveOff => "media_purge.archive_off",
            Self::DriveNeedsConsent => "media_purge.drive_needs_consent",
            Self::Drive(error) => error.log_fields().error_kind,
            Self::JobNotDone => "media_purge.job_not_done",
            Self::Job(error) => error.kind(),
        }
    }
}

/// Checks the archive of call folders against Drive, for one purge run. The run asks the server
/// for one Drive grant, at its first check, and the client renews the token when Drive refuses
/// it.
#[derive(Debug)]
pub struct ArchiveCheck {
    grants: DriveGrantClient,
    /// The run's grant, set at the first check. A grant request that failed in a way that may
    /// pass leaves it unset, so the next check asks again.
    drive: OnceCell<DriveAccess>,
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
            drive: OnceCell::new(),
        })
    }

    /// Checks that Drive holds every file of `manifest` now, in `drive_folder_id`, by the
    /// receipt the archive step left in `folder`. A folder with no receipt, as one archived
    /// before receipts stayed in the folder, gets the receipt built again from the Drive folder
    /// and saved, so a restore can read it after the purge.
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
        let saved: Option<ArchiveReceipt> = saved_record(folder, RECEIPT_FILE_NAME)?;
        if let Some(receipt) = &saved
            && receipt.drive_folder_id != drive_folder_id
        {
            return Err(PurgeRefusal::OtherDriveFolder);
        }
        let drive = self.drive().await?;
        let receipt = if let Some(receipt) = saved {
            receipt
        } else {
            let receipt = rebuild_receipt(drive_folder_id, manifest, drive)
                .await
                .map_err(PurgeRefusal::Drive)?;
            save_record(folder, RECEIPT_FILE_NAME, &receipt)?;
            receipt
        };
        verify_call(manifest, &receipt, drive)
            .await
            .map_err(PurgeRefusal::Drive)
    }

    /// The run's Drive client.
    async fn drive(&self) -> Result<&DriveClient, PurgeRefusal> {
        match self.drive.get_or_try_init(|| self.grants.drive()).await? {
            DriveAccess::Granted(drive) => Ok(drive),
            DriveAccess::ArchiveOff => Err(PurgeRefusal::ArchiveOff),
            DriveAccess::NeedsConsent { .. } => Err(PurgeRefusal::DriveNeedsConsent),
        }
    }
}

impl DesktopJobQueue {
    /// Closes the job of `folder` for the purge, in one transaction: a done job whose diarise
    /// step waits for its models is marked media gone, so no run starts after the delete. A
    /// folder with no job gets a done row with its media gone, so the app's start, which
    /// queues every folder the queue lacks, does not run a job on the purged folder.
    ///
    /// # Errors
    ///
    /// Returns `JobNotDone` when the job is in any state but done, `Job` with
    /// `FolderNotUtf8`, or with `UnreadableState` when a newer build wrote the row, or the
    /// database error.
    pub fn close_for_purge(&self, call_key: &CallKey, folder: &Path) -> Result<(), PurgeRefusal> {
        let folder_text = folder
            .to_str()
            .ok_or_else(|| DesktopJobError::FolderNotUtf8 {
                path: folder.to_path_buf(),
            })?;
        let mut connection = self.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(DesktopJobError::from)?;
        let Some((job_id, state_text)) = stored_job(&transaction, folder)? else {
            insert_closed(&transaction, call_key, folder_text)?;
            transaction.commit().map_err(DesktopJobError::from)?;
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

/// The id and stored state of the job of `folder`. Paths compare by component, as
/// `requeue_failed` does, so a trailing slash still finds the row.
fn stored_job(
    connection: &rusqlite::Connection,
    folder: &Path,
) -> Result<Option<(DesktopJobId, String)>, DesktopJobError> {
    let mut statement = connection.prepare("SELECT id, folder, state FROM call_media_jobs")?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, DesktopJobId>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .find(|(_, stored_folder, _)| Path::new(stored_folder) == folder)
        .map(|(job_id, _, state_text)| (job_id, state_text)))
}

/// A done row with its media gone, for a purged folder the queue never held.
fn insert_closed(
    connection: &rusqlite::Connection,
    call_key: &CallKey,
    folder_text: &str,
) -> Result<(), DesktopJobError> {
    let closed = DesktopJob::Done {
        speakers: SpeakerStep::Skipped {
            reason: SpeakerStepSkip::MediaGone,
        },
    };
    let now = Timestamp::now().to_string();
    connection.execute(
        "INSERT INTO call_media_jobs (call_key, folder, state, enqueued_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![call_key.as_str(), folder_text, state_json(&closed)?, now],
    )?;
    Ok(())
}
