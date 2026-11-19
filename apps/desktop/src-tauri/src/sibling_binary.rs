//! Finds the binaries the app spawns: the capture helper and the desktop job host. They sit
//! next to the app's executable, in the bundle and in a cargo target folder alike.

use std::path::PathBuf;

/// Overrides the folder, for a live run whose helpers were built into another target folder.
pub const BINARY_DIR_VARIABLE: &str = "LIFEFS_BIN_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiblingBinary {
    CaptureHelper,
    JobHost,
}

impl SiblingBinary {
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::CaptureHelper => "lifefs-capture",
            Self::JobHost => "lifefs-jobs",
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error(
    "{file_name} is not in {BINARY_DIR_VARIABLE}, next to the app or in the cargo target folder"
)]
pub struct BinaryMissing {
    file_name: &'static str,
}

/// # Errors
///
/// `BinaryMissing` when no candidate folder holds the binary.
pub fn locate(binary: SiblingBinary) -> Result<PathBuf, BinaryMissing> {
    let file_name = binary.file_name();
    let from_variable = std::env::var_os(BINARY_DIR_VARIABLE).map(PathBuf::from);
    let next_to_app = std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(PathBuf::from));
    // A dev build run from another target folder still finds helpers built with plain `cargo build`.
    let dev_target = cfg!(debug_assertions).then(|| {
        PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../target/debug"
        ))
    });
    [from_variable, next_to_app, dev_target]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(file_name))
        .find(|candidate| candidate.is_file())
        .ok_or(BinaryMissing { file_name })
}
