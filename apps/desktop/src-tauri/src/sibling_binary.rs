//! Finds the binaries the app spawns: the capture helper, the desktop job host and the app's own
//! server. They sit next to the app's executable, in the bundle and in a cargo target folder alike.

use std::path::PathBuf;

/// Overrides the folder, for a live run whose helpers were built into another target folder.
pub const BINARY_DIR_VARIABLE: &str = "LIFEFS_BIN_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiblingBinary {
    CaptureHelper,
    JobHost,
    Server,
}

impl SiblingBinary {
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::CaptureHelper => "lifefs-capture",
            Self::JobHost => "lifefs-jobs",
            Self::Server => "lifefs-server",
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{file_name} is not in {BINARY_DIR_VARIABLE} or next to the app")]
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
    // No guess at `<checkout>/target`: each worktree builds into its own target dir, so that
    // folder holds only stale helpers. `just dev` builds the helpers next to the app.
    [from_variable, next_to_app]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(file_name))
        .find(|candidate| candidate.is_file())
        .ok_or(BinaryMissing { file_name })
}
