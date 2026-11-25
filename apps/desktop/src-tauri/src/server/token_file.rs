//! Where this Mac keeps its two server tokens, and the app's read of them: owner-only files, or
//! the Keychain for a remote server chosen in Settings. The device token opens
//! the routes of the menu, the background tasks, Settings and the inspector; the main window token
//! opens the main window's routes (decision 68). The read itself is `lifefs-device-token`'s, the
//! same the job host uses; this module adds the paths and the log line for a token the app cannot
//! use.

use std::path::{Path, PathBuf};

use lifefs_device_token::{DeviceToken, DeviceTokenFile, DeviceTokenProblem};

/// Which token a request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenFile {
    Device,
    MainWindow,
}

/// Overrides the folder of both token files of a server the app does not run. `just dev` points it
/// at the dev server's tokens, so a dev run never reads or replaces the tokens of the live server.
const TOKEN_DIR_VARIABLE: &str = "LIFEFS_TOKEN_DIR";

/// The token folder relative to the home folder.
const DEFAULT_TOKEN_DIR: &str = ".config/lifefs";

impl TokenFile {
    const fn file_name(self) -> &'static str {
        match self {
            Self::Device => lifefs_device_token::DEVICE_TOKEN_FILE_NAME,
            Self::MainWindow => lifefs_device_token::MAIN_WINDOW_TOKEN_FILE_NAME,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::MainWindow => "main window",
        }
    }
}

/// Where a server's two tokens are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenStore {
    /// Owner-only files in a folder. `None` when no folder could be found; the app then reads
    /// no token.
    Folder(Option<PathBuf>),
    /// The Keychain, for a remote server chosen in Settings.
    Keychain,
}

/// Where one token was read from.
#[derive(Debug, Clone)]
pub(super) enum TokenPlace {
    File(PathBuf),
    NoFolder,
    Keychain,
}

/// One token as read when the client was made, with its place.
#[derive(Debug, Clone)]
pub(super) struct ReadToken {
    pub(super) place: TokenPlace,
    pub(super) token: Result<DeviceToken, DeviceTokenProblem>,
}

impl ReadToken {
    /// Reads `file` from `store`. No folder: no token.
    pub(super) fn read(file: TokenFile, store: &TokenStore) -> Self {
        match store {
            TokenStore::Folder(Some(folder)) => {
                let path = folder.join(file.file_name());
                Self {
                    token: read_token(file, &path),
                    place: TokenPlace::File(path),
                }
            }
            TokenStore::Folder(None) => Self {
                token: Err(DeviceTokenProblem::Missing),
                place: TokenPlace::NoFolder,
            },
            TokenStore::Keychain => Self {
                token: super::keychain::read(file),
                place: TokenPlace::Keychain,
            },
        }
    }

    /// Where the token is, as the user writes it, for a message: `~` stands for the home
    /// folder.
    pub(super) fn shown_place(&self, file: TokenFile) -> String {
        match &self.place {
            TokenPlace::File(path) => shown_path(path),
            TokenPlace::NoFolder => file.file_name().to_owned(),
            TokenPlace::Keychain => super::keychain::shown_place(file),
        }
    }
}

/// The token folder of a server the app does not run: `LIFEFS_TOKEN_DIR`, else `~/.config/lifefs`.
/// `None` with no home folder, or with a `LIFEFS_TOKEN_DIR` that is not an absolute path.
#[must_use]
pub fn external_token_dir() -> Option<PathBuf> {
    match std::env::var_os(TOKEN_DIR_VARIABLE) {
        Some(folder) if Path::new(&folder).is_absolute() => Some(PathBuf::from(folder)),
        // A relative folder would follow the working directory; falling back to the default
        // would read the live server's tokens. The app reads no token instead.
        Some(_) => {
            crate::log::warn(
                "token_file.dir_relative",
                "LIFEFS_TOKEN_DIR is not an absolute path; the app reads no token",
            );
            None
        }
        None => Some(
            directories::BaseDirs::new()?
                .home_dir()
                .join(DEFAULT_TOKEN_DIR),
        ),
    }
}

fn shown_path(path: &Path) -> String {
    let home = directories::BaseDirs::new().map(|base| base.home_dir().to_path_buf());
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(inside_home) => format!("~/{}", inside_home.display()),
        None => path.display().to_string(),
    }
}

/// Reads the token at `path`. A problem other than a missing file is logged, as only the log
/// tells an unreadable file from an absent one.
fn read_token(file: TokenFile, path: &Path) -> Result<DeviceToken, DeviceTokenProblem> {
    let read = DeviceTokenFile::at(path.to_path_buf()).read();
    if let Err(problem) = &read {
        log_problem(file, *problem);
    }
    read
}

fn log_problem(file: TokenFile, problem: DeviceTokenProblem) {
    let name = file.name();
    match problem {
        DeviceTokenProblem::Missing => {}
        DeviceTokenProblem::Exposed => crate::log::warn(
            "token_file.exposed",
            &format!(
                "the {name} token file is readable by group or others, or owned by another user"
            ),
        ),
        DeviceTokenProblem::Unreadable => crate::log::warn(
            "token_file.read_failed",
            &format!("could not read the {name} token file"),
        ),
        DeviceTokenProblem::Malformed => crate::log::warn(
            "token_file.malformed",
            &format!("the {name} token holds characters an HTTP header cannot carry"),
        ),
    }
}
