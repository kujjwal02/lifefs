//! What the app's restore of a purged call (decision 95) asks of the job side: the receipt the
//! archive step left in the call folder, which the purge keeps, and the Drive grant. The
//! download and its checks belong to `lifefs-media-archive`.

use std::path::Path;

use lifefs_media_archive::{ArchiveError, ArchiveReceipt, PurgeRecord, restore_call};

use crate::error::DesktopJobError;
use crate::purge_gate::{ArchiveCheck, DriveRefusal, granted};
use crate::step_record::{RECEIPT_FILE_NAME, saved_record};

/// Why a restore did not put the files back.
#[derive(Debug, thiserror::Error)]
pub enum RestoreRefusal {
    /// The call folder holds no archive receipt, so this Mac cannot name the Drive files.
    #[error("the call folder holds no archive receipt")]
    NoReceipt,
    #[error("the Drive copy cannot be reached: {0}")]
    Drive(#[source] DriveRefusal),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Job(#[from] DesktopJobError),
}

impl RestoreRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::NoReceipt => "media_restore.no_receipt",
            Self::Drive(refusal) => refusal.kind(),
            Self::Archive(error) => error.log_fields().error_kind,
            Self::Job(error) => error.kind(),
        }
    }
}

impl ArchiveCheck {
    /// Downloads every file the receipt in `folder` names back into `folder`, then removes the
    /// folder's purge record, so the next purge of the call writes its own time.
    ///
    /// # Errors
    ///
    /// `NoReceipt`, `Drive` when no grant gives access to the Drive that holds the copy, `Archive` for what the download refuses, and `Job` for an unreadable receipt.
    pub async fn restore(&self, folder: &Path) -> Result<(), RestoreRefusal> {
        let receipt: ArchiveReceipt =
            saved_record(folder, RECEIPT_FILE_NAME)?.ok_or(RestoreRefusal::NoReceipt)?;
        let access = self
            .drive(receipt.drive_account.as_ref())
            .await
            .map_err(RestoreRefusal::Drive)?;
        let drive = granted(&access).map_err(RestoreRefusal::Drive)?;
        restore_call(&receipt, folder, drive).await?;
        PurgeRecord::remove(folder)?;
        Ok(())
    }
}
