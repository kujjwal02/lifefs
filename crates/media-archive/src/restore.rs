//! Download of an archived call back into a local folder.

use std::path::Path;

use crate::drive::DriveClient;
use crate::error::ArchiveError;
use crate::receipt::ArchiveReceipt;

/// Downloads every file of `receipt` into `into` under its relative path, and checks size and
/// SHA-256 before the file takes its final name. A file that is already there with the right
/// content is kept; one with other content stops the restore and stays as it is.
///
/// # Errors
/// [`ArchiveError`] when Drive no longer holds a file, a download differs from the receipt, or a
/// local file cannot be written.
pub async fn restore_call(
    receipt: &ArchiveReceipt,
    into: &Path,
    drive: &DriveClient,
) -> Result<(), ArchiveError> {
    let _ = (receipt, into, drive);
    todo!("restore body lands in the next commit")
}
