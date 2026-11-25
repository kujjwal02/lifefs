//! The device token, kept in an owner-only file (decision 52). The job host and its Deepgram
//! client read the file through this type. The token prints as `<set>`, so no log
//! or debug output can show it.
//!
//! Each caller reads the file again before each use, so a device paired again while a process
//! runs sends its new token. A token kept elsewhere, such as the macOS Keychain, reaches a
//! process as text and becomes a `DeviceTokenSource::Given`.

use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct DeviceToken(String);

impl fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<set>")
    }
}

impl DeviceToken {
    /// The token in `text`, with surrounding whitespace dropped.
    ///
    /// # Errors
    ///
    /// `Missing` for blank text, `Malformed` for characters an HTTP header cannot carry.
    pub fn parse(text: &str) -> Result<Self, DeviceTokenProblem> {
        let token = text.trim();
        if token.is_empty() {
            Err(DeviceTokenProblem::Missing)
        } else if token.bytes().all(|byte| byte.is_ascii_graphic()) {
            Ok(Self(token.to_owned()))
        } else {
            Err(DeviceTokenProblem::Malformed)
        }
    }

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

/// The device token's file name in a token folder. The desktop app reads it there, and a server
/// that issues the app's tokens writes it there.
pub const DEVICE_TOKEN_FILE_NAME: &str = "device.token";
/// The main window token's file name in the same folder (decision 68).
pub const MAIN_WINDOW_TOKEN_FILE_NAME: &str = "main-window.token";

impl DeviceTokenFile {
    #[must_use]
    pub const fn at(path: PathBuf) -> Self {
        Self { path }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `token` to a new file only its owner can read or write, and syncs it. Its folder
    /// is made owner-only when missing. A failed write removes the partial file.
    ///
    /// # Errors
    ///
    /// When the file exists already, or cannot be created or written.
    #[cfg(unix)]
    pub fn create_new(&self, token: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        if let Some(folder) = self
            .path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)?;
        let written = writeln!(file, "{token}").and_then(|()| file.sync_all());
        drop(file);
        written.inspect_err(|_| {
            // A partial token file is no use to anyone. The write error is the one reported.
            std::fs::remove_file(&self.path).ok();
        })
    }

    /// Removes the file. A missing file counts as removed.
    ///
    /// # Errors
    ///
    /// When the file is there and cannot be removed.
    pub fn remove(&self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            Ok(()) | Err(_) => Ok(()),
        }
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
        DeviceToken::parse(&text)
    }
}

/// Where a process gets the device token for each request.
#[derive(Debug, Clone)]
pub enum DeviceTokenSource {
    /// The owner-only file, read again before each use.
    File(DeviceTokenFile),
    /// A token handed over at start, which the process cannot read again.
    Given(DeviceToken),
}

impl DeviceTokenSource {
    /// The token for the next request.
    ///
    /// # Errors
    ///
    /// The file's `DeviceTokenProblem`; a given token never fails.
    pub fn read(&self) -> Result<DeviceToken, DeviceTokenProblem> {
        match self {
            Self::File(file) => file.read(),
            Self::Given(token) => Ok(token.clone()),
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
