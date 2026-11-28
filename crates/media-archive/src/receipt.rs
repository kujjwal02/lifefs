//! What a verified archive leaves behind: the Drive ids a restore needs, and for a stem sent as
//! FLAC the size and SHA-256 of that FLAC.

use lifefs_core::{DriveFileId, GoogleEmail, MediaPath, Sha256Hex};
use serde::{Deserialize, Serialize};

use crate::flac_copy::flac_name;

/// The bytes Drive holds for one archived file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriveForm {
    /// The local file's own bytes, under its own name. A receipt saved before stems went up as
    /// FLAC reads as this.
    #[default]
    Original,
    /// A WAV stem as lossless FLAC, under the stem's name with a `.flac` ending. The archive
    /// run decoded this FLAC and got the local file's size and SHA-256 before it sent a byte,
    /// so a Drive file with `bytes` and `sha256` is a copy of the stem.
    Flac { bytes: u64, sha256: Sha256Hex },
}

impl DriveForm {
    const fn is_original(&self) -> bool {
        matches!(self, Self::Original)
    }
}

/// One file that Drive holds. `bytes` and `sha256` are the local file's, as in the manifest;
/// `drive_form` says which bytes Drive holds for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedFile {
    pub relative_path: MediaPath,
    pub drive_file_id: DriveFileId,
    pub bytes: u64,
    pub sha256: Sha256Hex,
    #[serde(default, skip_serializing_if = "DriveForm::is_original")]
    pub drive_form: DriveForm,
}

impl ArchivedFile {
    /// The file's name at Drive.
    pub(crate) fn drive_name(&self) -> String {
        let name = self.relative_path.parts().1;
        match &self.drive_form {
            DriveForm::Original => name.to_owned(),
            DriveForm::Flac { .. } => flac_name(name),
        }
    }

    /// The size and SHA-256 Drive must report for the file.
    pub(crate) const fn drive_content(&self) -> (u64, &Sha256Hex) {
        match &self.drive_form {
            DriveForm::Original => (self.bytes, &self.sha256),
            DriveForm::Flac { bytes, sha256 } => (*bytes, sha256),
        }
    }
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
