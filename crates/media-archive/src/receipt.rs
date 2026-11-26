//! What a verified archive leaves behind: the Drive ids a restore needs.

use lifefs_core::{DriveFileId, GoogleEmail, MediaPath, Sha256Hex};
use serde::{Deserialize, Serialize};

/// One file that Drive holds with the size and checksum of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedFile {
    pub relative_path: MediaPath,
    pub drive_file_id: DriveFileId,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

/// Every file of one call, verified at Drive. The caller stores it next to the call folder and
/// writes `drive_folder_id` and `drive_account` into the `MediaArchived` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveReceipt {
    pub drive_folder_id: DriveFileId,
    /// The account whose Drive holds the copy. Absent in a receipt saved before receipts named
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_account: Option<GoogleEmail>,
    pub files: Vec<ArchivedFile>,
}
