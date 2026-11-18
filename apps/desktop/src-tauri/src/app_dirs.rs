//! The desktop app's folders. Host mode runs before Tauri starts, so the folders come from the
//! bundle identifier here, not from Tauri's path resolver.

use std::path::{Path, PathBuf};

/// Matches `identifier` in `tauri.conf.json` and `tauri.dev.conf.json`. A dev build keeps its own
/// data, so it never drains or overwrites the installed app's outbox.
pub const IDENTIFIER: &str = if cfg!(debug_assertions) {
    "app.lifefs.dev.desktop"
} else {
    "app.lifefs.desktop"
};

/// Overrides the data folder for live runs, as the native host does.
pub const DATA_DIR_VARIABLE: &str = "LIFEFS_DATA_DIR";

#[derive(Debug, Clone)]
pub struct AppDirs {
    data_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
#[error("the OS reports no home folder, so lifefs has no data folder")]
pub struct NoHomeFolder;

impl AppDirs {
    /// # Errors
    ///
    /// `NoHomeFolder` when the OS reports none and `LIFEFS_DATA_DIR` is unset.
    pub fn locate() -> Result<Self, NoHomeFolder> {
        if let Some(folder) = std::env::var_os(DATA_DIR_VARIABLE) {
            return Ok(Self {
                data_dir: PathBuf::from(folder),
            });
        }
        let base = directories::BaseDirs::new().ok_or(NoHomeFolder)?;
        Ok(Self {
            data_dir: base.data_dir().join(IDENTIFIER),
        })
    }

    /// Holds `settings.json` and `outbox.sqlite`, shared with host mode.
    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    #[must_use]
    pub fn logs(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    #[must_use]
    pub fn crash_dumps(&self) -> PathBuf {
        self.data_dir.join("dumps")
    }

    #[must_use]
    pub fn desktop_settings(&self) -> PathBuf {
        lifefs_settings::DesktopSettings::file_in(&self.data_dir)
    }

    /// The SQLite outbox the native host writes and the drainer empties.
    #[must_use]
    pub fn outbox(&self) -> PathBuf {
        self.data_dir.join("outbox.sqlite")
    }
}
