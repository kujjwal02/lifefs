//! The device token, read from an owner-only file (decision 52). It prints as `<set>`, so no log
//! or debug output can show it.

use std::fmt;
use std::path::PathBuf;

/// Overrides the token file path in every build.
const TOKEN_FILE_VARIABLE: &str = "LIFEFS_DEVICE_TOKEN_FILE";
/// Relative to the home folder.
const DEFAULT_TOKEN_FILE: &str = ".config/lifefs/device.token";

#[derive(Clone)]
pub struct DeviceToken(String);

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
    /// Group or others can read the file, so it is not trusted.
    Exposed {
        path: PathBuf,
    },
}

impl DeviceToken {
    /// Reads the token file. A file that group or others can read is refused, as ssh does with a
    /// private key.
    #[must_use]
    pub fn read() -> TokenFile {
        let Some(path) = token_path() else {
            return TokenFile::Missing;
        };
        if is_exposed(&path) {
            crate::log::warn(
                "token_file.exposed",
                "the device token file is readable by group or others",
            );
            return TokenFile::Exposed { path };
        }
        match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => TokenFile::Present(Self(text.trim().to_owned())),
            Ok(_) => TokenFile::Missing,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TokenFile::Missing,
            Err(_) => {
                crate::log::warn(
                    "token_file.read_failed",
                    "could not read the device token file",
                );
                TokenFile::Missing
            }
        }
    }

    /// The token text, for the `Authorization` header and the webview's client only.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

fn token_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(TOKEN_FILE_VARIABLE) {
        return Some(PathBuf::from(path));
    }
    Some(
        directories::BaseDirs::new()?
            .home_dir()
            .join(DEFAULT_TOKEN_FILE),
    )
}

#[cfg(unix)]
fn is_exposed(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    const GROUP_OR_OTHERS: u32 = 0o077;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & GROUP_OR_OTHERS != 0)
}

#[cfg(not(unix))]
fn is_exposed(_path: &std::path::Path) -> bool {
    false
}
