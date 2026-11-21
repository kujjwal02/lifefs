//! Where this Mac keeps its two server tokens, and the app's read of them. The device token opens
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

/// Overrides the folder of both token files. `just dev` points it at the dev server's tokens, so
/// a dev run never reads or replaces the tokens of the live server.
const TOKEN_DIR_VARIABLE: &str = "LIFEFS_TOKEN_DIR";

/// The token folder relative to the home folder.
const DEFAULT_TOKEN_DIR: &str = ".config/lifefs";

impl TokenFile {
    const fn file_name(self) -> &'static str {
        match self {
            Self::Device => "device.token",
            Self::MainWindow => "main-window.token",
        }
    }

    /// The file. `None` with no home folder and no `LIFEFS_TOKEN_DIR`, or with a
    /// `LIFEFS_TOKEN_DIR` that is not an absolute path.
    fn path(self) -> Option<PathBuf> {
        let folder = match std::env::var_os(TOKEN_DIR_VARIABLE) {
            Some(folder) if Path::new(&folder).is_absolute() => PathBuf::from(folder),
            // A relative folder would follow the working directory; falling back to the default
            // would read the live server's tokens. The app reads no token instead.
            Some(_) => {
                crate::log::warn(
                    "token_file.dir_relative",
                    "LIFEFS_TOKEN_DIR is not an absolute path; the app reads no token",
                );
                return None;
            }
            None => directories::BaseDirs::new()?
                .home_dir()
                .join(DEFAULT_TOKEN_DIR),
        };
        Some(folder.join(self.file_name()))
    }

    /// The file as the user writes it, for a message. `~` stands for the home folder.
    #[must_use]
    pub fn shown_path(self) -> String {
        std::env::var_os(TOKEN_DIR_VARIABLE).map_or_else(
            || format!("~/{DEFAULT_TOKEN_DIR}/{}", self.file_name()),
            |folder| {
                PathBuf::from(folder)
                    .join(self.file_name())
                    .display()
                    .to_string()
            },
        )
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::MainWindow => "main window",
        }
    }
}

/// One token as read when the client was made, with its file.
#[derive(Debug, Clone)]
pub(super) struct ReadToken {
    pub(super) path: Option<PathBuf>,
    pub(super) token: Result<DeviceToken, DeviceTokenProblem>,
}

impl ReadToken {
    pub(super) fn read(file: TokenFile) -> Self {
        let path = file.path();
        Self {
            token: read_token(file, path.as_deref()),
            path,
        }
    }
}

/// The device token file, for the job host that reads it itself. `None` when [`TokenFile::path`]
/// has none.
#[must_use]
pub fn device_token_path() -> Option<PathBuf> {
    TokenFile::Device.path()
}

/// Reads the token at `path`. A problem other than a missing file is logged, as only the log
/// tells an unreadable file from an absent one.
fn read_token(file: TokenFile, path: Option<&Path>) -> Result<DeviceToken, DeviceTokenProblem> {
    let Some(path) = path else {
        return Err(DeviceTokenProblem::Missing);
    };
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
