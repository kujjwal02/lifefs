//! What the app's media purge asks of the job side before it deletes a call folder's media:
//! that Drive holds the archive today, or for a video purge that no copy landed meanwhile, and
//! that no job of the folder can run again. The purge owns the deletes; this module owns the
//! receipt, the Drive grant and the queue row.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use lifefs_core::CallKey;
use lifefs_core::{DriveFileId, GoogleEmail, MediaManifest, PurgeKept};
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{
    ArchiveError, ArchiveReceipt, DriveClient, DriveError, rebuild_receipt, verify_call,
};
use rusqlite::TransactionBehavior;
use tokio::sync::Mutex;

use crate::drive_grant::{DriveAccess, DriveGrantClient, DrivePurpose};
use crate::error::DesktopJobError;
use crate::failure::may_pass;
use crate::job::{ArchiveRun, DesktopJob, DesktopJobEvent, DesktopJobId};
use crate::job_history::{NewJob, store_new_job, store_step};
use crate::queue::{DesktopJobQueue, parse_state};
use crate::speaker_models::{SpeakerStep, SpeakerStepSkip};
use crate::step_record::{RECEIPT_FILE_NAME, save_record, saved_record};

/// Why the purge must keep a folder's media.
#[derive(Debug, thiserror::Error)]
pub enum PurgeRefusal {
    #[error("the folder's receipt names another Drive folder than the server's record")]
    OtherDriveFolder,
    /// No Drive can be asked for the copy.
    #[error(transparent)]
    Grant(#[from] DriveRefusal),
    /// A video purge found the archive's receipt: a Drive copy landed after the server marked
    /// the record. The server moves the record to `Archived` when the archive line arrives, and
    /// the purge of every file takes the call over.
    #[error("a Drive copy of the folder landed after the video purge mark")]
    CopyLanded,
    #[error("Drive does not hold the archive as the receipt says: {0}")]
    Drive(#[source] ArchiveError),
    /// The folder's job is not done, so a run could write records after the purge.
    #[error("the folder's job has not finished")]
    JobNotDone,
    /// A video purge keeps the stems, and the job's speaker step still waits for its models to
    /// run on them. The purge waits for that run, so the call keeps its speakers.
    #[error("the folder's speaker step waits for its models")]
    SpeakersWaiting,
    #[error(transparent)]
    Job(#[from] DesktopJobError),
}

impl PurgeRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::OtherDriveFolder => "media_purge.other_drive_folder",
            Self::Grant(refusal) => refusal.kind(),
            Self::CopyLanded => "media_purge.copy_landed",
            Self::Drive(error) => error.log_fields().error_kind,
            Self::JobNotDone => "media_purge.job_not_done",
            Self::SpeakersWaiting => "media_purge.speakers_waiting",
            Self::Job(error) => error.kind(),
        }
    }

    /// The reason the `media_purge_kept` line gives. A fault that may pass by itself gives
    /// none, so a passing network fault reads as nothing on the meeting page; the next pass
    /// tries again. A landed copy gives none either: the server's archive move ends the mark.
    #[must_use]
    pub fn kept_reason(&self) -> Option<PurgeKept> {
        match self {
            Self::Drive(ArchiveError::Drive(
                DriveError::Network { .. } | DriveError::AccessTokenExpired,
            ))
            | Self::CopyLanded => None,
            Self::Job(error) | Self::Grant(DriveRefusal::Job(error)) if may_pass(error) => None,
            Self::OtherDriveFolder => Some(PurgeKept::OtherDriveFolder),
            Self::Grant(DriveRefusal::ArchiveOff) => Some(PurgeKept::ArchiveOff),
            Self::Grant(DriveRefusal::DriveNeedsConsent) => Some(PurgeKept::DriveNeedsConsent),
            Self::Drive(_) => Some(PurgeKept::ArchiveNotVerified),
            Self::JobNotDone | Self::SpeakersWaiting => Some(PurgeKept::JobOpen),
            Self::Job(_) | Self::Grant(DriveRefusal::Job(_)) => Some(PurgeKept::LocalFault),
        }
    }
}

/// Why no Drive can be asked for a call's copy: the part of a refusal the grant alone gives,
/// shared by the purge, the restore and the erase.
#[derive(Debug, thiserror::Error)]
pub enum DriveRefusal {
    /// The record names no account and the Drive copy is off, or the keeper changed.
    #[error("no account's Drive can be asked for the copy")]
    ArchiveOff,
    #[error("the Google sign-in gives no Drive access")]
    DriveNeedsConsent,
    #[error(transparent)]
    Job(#[from] DesktopJobError),
}

impl DriveRefusal {
    /// The `error.kind` log value. The purge, the restore and the erase log the same one.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ArchiveOff => "drive.archive_off",
            Self::DriveNeedsConsent => "drive.needs_consent",
            Self::Job(error) => error.kind(),
        }
    }
}

/// What a purge leaves in the call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeLeaves {
    /// Every media file goes.
    NoMedia,
    /// The video goes and the stems stay (decision 112).
    Stems,
}

/// Checks the archive of call folders against Drive, and erases a purged meeting's copies, for
/// one purge run. The run asks the server for one Drive grant per account that holds a copy, at
/// its first use, and each client renews its token when Drive refuses it.
#[derive(Debug)]
pub struct ArchiveCheck {
    grants: DriveGrantClient,
    /// The run's grants by the account that holds the copies. `None`: copies whose account is
    /// unknown, which the keeper's grant reads. A grant request that failed in a way that may
    /// pass stores nothing, so the next check asks again.
    drives: Mutex<HashMap<Option<GoogleEmail>, Arc<DriveAccess>>>,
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
            drives: Mutex::default(),
        })
    }

    /// Checks that Drive holds every file of `manifest` now, in `drive_folder_id` in `holder`'s
    /// Drive, by the receipt the archive step left in `folder`. A folder with no receipt, as one archived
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
        drive_folder_id: &DriveFileId,
        holder: Option<&GoogleEmail>,
    ) -> Result<(), PurgeRefusal> {
        let saved: Option<ArchiveReceipt> = saved_record(folder, RECEIPT_FILE_NAME)?;
        if let Some(receipt) = &saved
            && receipt.drive_folder_id != *drive_folder_id
        {
            return Err(PurgeRefusal::OtherDriveFolder);
        }
        let holder = holder.or_else(|| {
            saved
                .as_ref()
                .and_then(|receipt| receipt.drive_account.as_ref())
        });
        let access = self.drive(holder).await?;
        let drive = granted(&access)?;
        let receipt = if let Some(receipt) = saved {
            receipt
        } else {
            let receipt = rebuild_receipt(folder, drive_folder_id, manifest, drive)
                .await
                .map_err(PurgeRefusal::Drive)?;
            save_record(folder, RECEIPT_FILE_NAME, &receipt)?;
            receipt
        };
        verify_call(manifest, &receipt, drive)
            .await
            .map_err(PurgeRefusal::Drive)
    }

    /// The run's grant for copies in `holder`'s Drive: a stored-files grant for a known
    /// account, else the keeper's.
    pub(crate) async fn drive(
        &self,
        holder: Option<&GoogleEmail>,
    ) -> Result<Arc<DriveAccess>, DriveRefusal> {
        let key = holder.cloned();
        let mut drives = self.drives.lock().await;
        if let Some(access) = drives.get(&key) {
            return Ok(Arc::clone(access));
        }
        let purpose = match holder {
            Some(account) => DrivePurpose::StoredFiles {
                account: account.clone(),
            },
            None => DrivePurpose::NewUpload,
        };
        let access = Arc::new(self.grants.drive(&purpose).await?);
        drives.insert(key, Arc::clone(&access));
        Ok(access)
    }
}

/// The Drive client of a grant, or why the grant gives none.
pub(crate) const fn granted(access: &DriveAccess) -> Result<&DriveClient, DriveRefusal> {
    match access {
        DriveAccess::Granted(drive) => Ok(drive),
        DriveAccess::CopyOff | DriveAccess::KeeperChanged => Err(DriveRefusal::ArchiveOff),
        DriveAccess::NeedsConsent { .. } => Err(DriveRefusal::DriveNeedsConsent),
    }
}

impl DesktopJobQueue {
    /// Refuses the purge of `folder` while its job runs or may run. The purge asks before it
    /// checks Drive: that check may write the folder's receipt, which a running archive step
    /// writes too.
    ///
    /// # Errors
    ///
    /// Returns `JobNotDone` when the job is in any state but done, `Job` with `UnreadableState`
    /// when a newer build wrote the row, or the database error.
    pub fn refuse_unfinished_job(&self, folder: &Path) -> Result<(), PurgeRefusal> {
        let connection = self.lock();
        let Some((job_id, state_text)) = stored_job(&connection, folder)? else {
            return Ok(());
        };
        job_is_done(&parse_state(job_id, &state_text)?)
    }

    /// Closes the job of `folder` for the purge, in one transaction: a done job whose diarise
    /// step waits for its models is marked media gone, so no run starts after the delete. A
    /// purge that leaves the stems refuses that job instead: the diarise runs on the stems once
    /// the models are on disk, and the purge follows it. A folder with no job gets a done row
    /// with its media gone, so the app's start, which queues every folder the queue lacks, does
    /// not run a job on the purged folder.
    ///
    /// # Errors
    ///
    /// Returns `JobNotDone` when the job is in any state but done, `SpeakersWaiting` for a purge
    /// that leaves the stems while the diarise waits for its models, `Job` with
    /// `FolderNotUtf8`, or with `UnreadableState` when a newer build wrote the row, or the
    /// database error.
    pub fn close_for_purge(
        &self,
        call_key: &CallKey,
        folder: &Path,
        leaves: PurgeLeaves,
    ) -> Result<(), PurgeRefusal> {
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
        job_is_done(&state)?;
        match &state {
            DesktopJob::Done {
                speakers: SpeakerStep::Skipped { reason },
                ..
            } if reason.waits_for_models() => {
                match leaves {
                    PurgeLeaves::NoMedia => {}
                    PurgeLeaves::Stems => return Err(PurgeRefusal::SpeakersWaiting),
                }
                store_step(
                    &transaction,
                    job_id,
                    &state,
                    DesktopJobEvent::SpeakerMediaGone,
                )?;
            }
            DesktopJob::Done { .. } => {}
            // `job_is_done` refused these above.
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

/// Refuses a video purge of `folder` once the archive's receipt is in it. The caller holds the
/// folder's `archive.lock`, so no archive step writes the receipt meanwhile.
///
/// # Errors
///
/// Returns `CopyLanded` when the folder holds the receipt, or `Job` when it cannot be read.
pub fn refuse_landed_copy(folder: &Path) -> Result<(), PurgeRefusal> {
    match saved_record::<ArchiveReceipt>(folder, RECEIPT_FILE_NAME)? {
        Some(_) => Err(PurgeRefusal::CopyLanded),
        None => Ok(()),
    }
}

/// The one rule of which jobs the purge may close: a done job only, since any other may still
/// run and write records after the delete.
const fn job_is_done(state: &DesktopJob) -> Result<(), PurgeRefusal> {
    match state {
        DesktopJob::Done { .. } => Ok(()),
        DesktopJob::Queued { .. }
        | DesktopJob::Running { .. }
        | DesktopJob::WaitingRetry { .. }
        | DesktopJob::AwaitingOwner { .. }
        | DesktopJob::Failed { .. } => Err(PurgeRefusal::JobNotDone),
    }
}

/// The id and stored state of the job of `folder`. Paths compare by component, as
/// `requeue_failed` does, so a trailing slash still finds the row.
pub(crate) fn stored_job(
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
    // `Ran`: a purged folder has no media left to copy, so no Drive copy turned on queues it.
    let closed = DesktopJob::Done {
        speakers: SpeakerStep::Skipped {
            reason: SpeakerStepSkip::MediaGone,
        },
        archive: ArchiveRun::Ran,
    };
    store_new_job(
        connection,
        call_key,
        folder_text,
        &closed,
        NewJob::ClosedForPurge,
    )
}
