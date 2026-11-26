//! What the app's erase of a purged meeting's media (decision 93) asks of the job side: the
//! Drive grant for the Drive folder's delete, and the folder's job row. The erase removes the
//! whole call folder, the job's records with it, so the row goes after the erase.

use std::path::Path;

use lifefs_core::{CallFolderName, DriveFileId, GoogleEmail};
use lifefs_media_archive::{
    ArchiveError, ArchiveReceipt, ArchivedCopy, EraseTarget, ErasedMedia, erase_call_media,
};
use rusqlite::{TransactionBehavior, params};

use crate::error::DesktopJobError;
use crate::job::DesktopJob;
use crate::purge_gate::{ArchiveCheck, PurgeRefusal, granted, stored_job};
use crate::queue::{DesktopJobQueue, parse_state};
use crate::step_record::{RECEIPT_FILE_NAME, saved_record};

/// Why the erase of a call's media waits. The next purge pass tries again.
#[derive(Debug, thiserror::Error)]
pub enum EraseRefusal {
    /// The folder's job runs or is due to run, and would find its folder gone mid-run.
    #[error("the folder's job may run now")]
    JobMayRun,
    #[error("the Drive copy cannot be reached: {0}")]
    Drive(#[source] PurgeRefusal),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Job(#[from] DesktopJobError),
}

impl EraseRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::JobMayRun => "media_erase.job_may_run",
            Self::Drive(refusal) => refusal.kind(),
            Self::Archive(error) => error.log_fields().error_kind,
            Self::Job(error) => error.kind(),
        }
    }
}

/// Whether this Mac's job queue holds a row for a call folder. A row outlives the folder until
/// the erase is reported, so a run that finds the folder gone can tell its own earlier erase
/// from a folder that was never on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobRow {
    Present,
    Absent,
}

impl ArchiveCheck {
    /// Erases the call folder `call_folder` in `calls_dir` and, when the call was archived, its
    /// Drive folder `drive_folder_id` in `holder`'s Drive, through [`erase_call_media`]. A copy
    /// that is gone already counts as erased, so a pass may repeat it. With `holder` unknown the
    /// keeper's grant asks, and a missing Drive folder is refused, not erased.
    ///
    /// # Errors
    ///
    /// `Drive` when no grant gives Drive access while a Drive copy exists, and `Archive` for
    /// what the erase refuses.
    pub async fn erase(
        &self,
        calls_dir: &Path,
        call_folder: &CallFolderName,
        drive_folder_id: Option<&DriveFileId>,
        holder: Option<&GoogleEmail>,
    ) -> Result<ErasedMedia, EraseRefusal> {
        let Some(drive_folder_id) = drive_folder_id else {
            return Ok(erase_call_media(EraseTarget {
                calls_dir,
                call_folder,
                archived: ArchivedCopy::NotArchived,
            })
            .await?);
        };
        let access = self.drive(holder).await.map_err(EraseRefusal::Drive)?;
        let archived = ArchivedCopy::Drive {
            drive_folder_id,
            holder,
            drive: granted(&access).map_err(EraseRefusal::Drive)?,
        };
        Ok(erase_call_media(EraseTarget {
            calls_dir,
            call_folder,
            archived,
        })
        .await?)
    }

    /// [`Self::erase`] for a call folder no media record names, such as a second capture of a
    /// call (decision 97). The Drive folder comes from the archive receipt in the folder, so an
    /// archived copy goes too; a folder with no receipt was never archived.
    ///
    /// # Errors
    ///
    /// As [`Self::erase`], and `Job` for a receipt that does not read.
    pub async fn erase_unrecorded(
        &self,
        calls_dir: &Path,
        call_folder: &CallFolderName,
    ) -> Result<ErasedMedia, EraseRefusal> {
        let receipt: Option<ArchiveReceipt> =
            saved_record(&calls_dir.join(call_folder.as_str()), RECEIPT_FILE_NAME)?;
        let (drive_folder_id, holder) = receipt
            .map(|receipt| (receipt.drive_folder_id, receipt.drive_account))
            .unzip();
        self.erase(
            calls_dir,
            call_folder,
            drive_folder_id.as_ref(),
            holder.flatten().as_ref(),
        )
        .await
    }
}

impl DesktopJobQueue {
    /// Whether the erase of `folder` may run now, and whether this Mac holds a job row for it.
    /// Refuses while the job is queued, running or waiting for a retry. A job waiting for the
    /// owner, failed or done does not run by itself before the erase ends.
    ///
    /// # Errors
    ///
    /// `JobMayRun`, or `Job` for a row a newer build wrote or the database error.
    pub fn erase_hold(&self, folder: &Path) -> Result<JobRow, EraseRefusal> {
        let connection = self.lock();
        let Some((job_id, state_text)) = stored_job(&connection, folder)? else {
            return Ok(JobRow::Absent);
        };
        match parse_state(job_id, &state_text)? {
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. } => Err(EraseRefusal::JobMayRun),
            DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Failed { .. }
            | DesktopJob::Done { .. } => Ok(JobRow::Present),
        }
    }

    /// Deletes the job row of an erased `folder`, with its transitions, owner alerts and
    /// kept Stops and resumes: they name a call that no longer exists. The folder is gone, so no app start queues it again.
    ///
    /// # Errors
    ///
    /// The database error.
    pub fn forget_erased_job(&self, folder: &Path) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(folder_text) = folder.to_str() {
            transaction.execute(
                "DELETE FROM stop_marks WHERE folder = ?1",
                params![folder_text],
            )?;
        }
        let Some((job_id, _)) = stored_job(&transaction, folder)? else {
            transaction.commit()?;
            return Ok(());
        };
        for statement in [
            "DELETE FROM call_media_job_transitions WHERE job_id = ?1",
            "DELETE FROM owner_alerts WHERE job_id = ?1",
            "DELETE FROM call_media_jobs WHERE id = ?1",
        ] {
            transaction.execute(statement, params![job_id])?;
        }
        transaction.commit()?;
        Ok(())
    }
}
