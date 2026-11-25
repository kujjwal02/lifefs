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

    /// The capture supervisor's segment table.
    #[must_use]
    pub fn capture_segments(&self) -> PathBuf {
        self.data_dir.join("capture-segments.sqlite")
    }

    /// One folder per call, with its stems. Media links resolve here.
    #[must_use]
    pub fn call_media(&self) -> PathBuf {
        self.data_dir.join("calls")
    }

    /// The desktop job queue the app writes and `lifefs-jobs` works.
    #[must_use]
    pub fn desktop_jobs(&self) -> PathBuf {
        self.data_dir.join("desktop-jobs.sqlite")
    }

    /// The app's own server: its config, secrets key, both tokens and its Postgres. Owner-only.
    #[must_use]
    pub fn server(&self) -> PathBuf {
        self.data_dir.join("server")
    }

    /// The installed local models: the speech set and the speaker set.
    #[must_use]
    pub fn models(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    /// Which permissions the app has asked for, so a second ask opens System Settings. Its
    /// folder is owner-only, which the permissions crate requires.
    #[must_use]
    pub fn permission_marker(&self) -> PathBuf {
        self.data_dir.join("permissions").join("permissions-asked")
    }
}
