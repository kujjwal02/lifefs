//! What a verified archive leaves behind: the Drive ids a restore needs.

use serde::{Deserialize, Serialize};

/// One file that Drive holds with the size and checksum of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedFile {
    /// Path inside the call folder, with `/` separators, as in the manifest.
    pub relative_path: String,
    pub drive_file_id: String,
    pub bytes: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// Every file of one call, verified at Drive. The caller stores it next to the call folder and
/// writes `drive_folder_id` into the `MediaArchived` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveReceipt {
    pub drive_folder_id: String,
    pub files: Vec<ArchivedFile>,
}
