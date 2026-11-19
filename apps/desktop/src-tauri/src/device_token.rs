//! The device token, read from an owner-only file (decision 52). It prints as `<set>`, so no log
//! or debug output can show it. It serializes as its text, for the webview's server client.

use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::PathBuf;

/// Relative to the home folder.
const TOKEN_FILE: &str = ".config/lifefs/device.token";

#[derive(Clone)]
pub struct DeviceToken(String);

/// Writes the token text. Only `ServerConnection::Ready`, the webview's copy, serializes it.
impl serde::Serialize for DeviceToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<set>")
    }
}

/// What the token file holds, as the drainer and the webview need to tell apart.
#[derive(Debug, Clone)]
pub enum TokenFile {
    Present(DeviceToken),
    /// No file, an empty file or an unreadable one.
    Missing,
    /// Group or others can read the file, or another user owns it, so it is not trusted.
    Exposed {
        path: PathBuf,
    },
}

impl DeviceToken {
    /// Reads the token file. A file that group or others can read, or that another user owns, is
    /// refused, as ssh does with a private key. The checks run on the open handle, so a file
    /// swapped in after the check is never read.
    #[must_use]
    pub fn read() -> TokenFile {
        let Some(path) = token_path() else {
            return TokenFile::Missing;
        };
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return TokenFile::Missing;
            }
            Err(_) => return read_failed(),
        };
        match file.metadata() {
            Ok(metadata) if is_exposed(&metadata) => {
                crate::log::warn(
                    "token_file.exposed",
                    "the device token file is readable by group or others, or owned by another user",
                );
                return TokenFile::Exposed { path };
            }
            Ok(_) => {}
            Err(_) => return read_failed(),
        }
        let mut text = String::new();
        match file.read_to_string(&mut text) {
            Ok(_) if !text.trim().is_empty() => TokenFile::Present(Self(text.trim().to_owned())),
            Ok(_) => TokenFile::Missing,
            Err(_) => read_failed(),
        }
    }

    /// The token text, for the `Authorization` header and the webview's client only.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

fn read_failed() -> TokenFile {
    crate::log::warn(
        "token_file.read_failed",
        "could not read the device token file",
    );
    TokenFile::Missing
}

/// The token file, for a child process that reads it itself. `None` with no home folder.
#[must_use]
pub fn token_path() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().join(TOKEN_FILE))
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
