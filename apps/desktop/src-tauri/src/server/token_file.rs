//! Where this Mac keeps the device token, and the app's read of it. The read itself is
//! `lifefs-device-token`'s, the same the job host uses; this module adds the path and the log
//! line for a token the app cannot use.

use std::path::{Path, PathBuf};

use lifefs_device_token::{DeviceToken, DeviceTokenFile, DeviceTokenProblem};

/// Relative to the home folder.
const TOKEN_FILE: &str = ".config/lifefs/device.token";

/// The token file, for the job host that reads it itself. `None` with no home folder.
#[must_use]
pub fn device_token_path() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().join(TOKEN_FILE))
}

/// Reads the token at `path`. A problem other than a missing file is logged, as only the log
/// tells an unreadable file from an absent one.
pub(super) fn read_device_token(path: Option<&Path>) -> Result<DeviceToken, DeviceTokenProblem> {
    let Some(path) = path else {
        return Err(DeviceTokenProblem::Missing);
    };
    let read = DeviceTokenFile::at(path.to_path_buf()).read();
    if let Err(problem) = &read {
        log_problem(*problem);
    }
    read
}

fn log_problem(problem: DeviceTokenProblem) {
    match problem {
        DeviceTokenProblem::Missing => {}
        DeviceTokenProblem::Exposed => crate::log::warn(
            "token_file.exposed",
            "the device token file is readable by group or others, or owned by another user",
        ),
        DeviceTokenProblem::Unreadable => crate::log::warn(
            "token_file.read_failed",
            "could not read the device token file",
        ),
        DeviceTokenProblem::Malformed => crate::log::warn(
            "token_file.malformed",
            "the device token holds characters an HTTP header cannot carry",
        ),
    }
}
