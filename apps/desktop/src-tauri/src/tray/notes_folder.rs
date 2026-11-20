//! "Open notes folder" in the Recent notes submenu.

use std::path::PathBuf;

use lifefs_settings::NotesSettings;
use tauri::{AppHandle, Manager as _};
use tauri_plugin_opener::OpenerExt as _;

use crate::DesktopState;

/// Why the folder did not open. Each maps to one `error.kind`; the path never reaches a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderFault {
    NoHome,
    NotAbsolute,
    /// Finder opens a folder with an extension (`.app`, `.bundle`) as a package: it would launch.
    HasExtension,
    CreateFailed,
    OpenFailed,
}

impl FolderFault {
    const fn kind(self) -> &'static str {
        match self {
            Self::NoHome => "tray.notes_folder_no_home",
            Self::NotAbsolute => "tray.notes_folder_not_absolute",
            Self::HasExtension => "tray.notes_folder_has_extension",
            Self::CreateFailed => "tray.notes_folder_create_failed",
            Self::OpenFailed => "tray.notes_folder_open_failed",
        }
    }
}

/// Opens the folder the server names in Finder, creating it when the first note has not been
/// written yet. While the server is down, the default folder opens.
pub async fn open(app: &AppHandle) {
    let server = app.state::<DesktopState>().server();
    let named = server.notes_folder().await.ok().map(PathBuf::from);
    if let Err(fault) = open_folder(app, named) {
        crate::log::warn(fault.kind(), "could not open the notes folder");
    }
}

fn open_folder(app: &AppHandle, named: Option<PathBuf>) -> Result<(), FolderFault> {
    let folder = if let Some(folder) = named {
        folder
    } else {
        let home = directories::BaseDirs::new().ok_or(FolderFault::NoHome)?;
        NotesSettings::default().folder_or_default(home.home_dir())
    };
    if !folder.is_absolute() {
        return Err(FolderFault::NotAbsolute);
    }
    if folder.extension().is_some() {
        return Err(FolderFault::HasExtension);
    }
    std::fs::create_dir_all(&folder).map_err(|_| FolderFault::CreateFailed)?;
    app.opener()
        .open_path(folder.display().to_string(), None::<&str>)
        .map_err(|_| FolderFault::OpenFailed)
}
