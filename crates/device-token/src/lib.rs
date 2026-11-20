//! The device token, read from an owner-only file (decision 52). The job host and its Deepgram
//! client read the file through this type. The token prints as `<set>`, so no log
//! or debug output can show it.
//!
//! Each caller reads the file again before each use, so a device paired again while a process
//! runs sends its new token.

use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::PathBuf;

#[derive(Clone)]
pub struct DeviceToken(String);

impl fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<set>")
    }
}

impl DeviceToken {
    /// The token text, for the `Authorization` header only. It holds visible ASCII only, so it
    /// always fits a header.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

/// Why the token file gave no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTokenProblem {
    /// No file, or an empty one. The device is not paired.
    Missing,
    /// Group or others can read the file, or another user owns it, so it is not trusted.
    Exposed,
    /// The file is there and could not be read.
    Unreadable,
    /// The token holds characters an HTTP header cannot carry.
    Malformed,
}

impl fmt::Display for DeviceTokenProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Missing => "there is no device token; pair the device",
            Self::Exposed => "the device token file is readable by others; make it owner-only",
            Self::Unreadable => "the device token file could not be read",
            Self::Malformed => "the device token holds characters an HTTP header cannot carry",
        })
    }
}

/// Where the token lives. Cheap to clone; nothing is read until `read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenFile {
    path: PathBuf,
}

impl DeviceTokenFile {
    #[must_use]
    pub const fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// Reads the file now. A file that group or others can read, or that another user owns, is
    /// refused, as ssh does with a private key. The checks run on the open handle, so a file
    /// swapped in after the check is never read.
    ///
    /// # Errors
    ///
    /// Returns the `DeviceTokenProblem` that kept the token from being read.
    pub fn read(&self) -> Result<DeviceToken, DeviceTokenProblem> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(DeviceTokenProblem::Missing);
            }
            Err(_) => return Err(DeviceTokenProblem::Unreadable),
        };
        let metadata = file
            .metadata()
            .map_err(|_| DeviceTokenProblem::Unreadable)?;
        if is_exposed(&metadata) {
            return Err(DeviceTokenProblem::Exposed);
        }
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|_| DeviceTokenProblem::Unreadable)?;
        let token = text.trim();
        if token.is_empty() {
            Err(DeviceTokenProblem::Missing)
        } else if token.bytes().all(|byte| byte.is_ascii_graphic()) {
            Ok(DeviceToken(token.to_owned()))
        } else {
            Err(DeviceTokenProblem::Malformed)
        }
    }
}

#[cfg(unix)]
fn is_exposed(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    const GROUP_OR_OTHERS: u32 = 0o077;
    metadata.mode() & GROUP_OR_OTHERS != 0 || metadata.uid() != rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn is_exposed(_metadata: &std::fs::Metadata) -> bool {
    false
}
