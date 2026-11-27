//! The owner's note template (decision 116): one file at a fixed place in the installed app's
//! data folder, `~/Library/Application Support/app.lifefs.desktop/note.md.j2` on the Mac. No
//! setting names it. The server reads it at each render and Settings opens it, and both find it
//! through [`owner_template_path`], so they cannot disagree. The server learns no app folder from
//! its config: the owner's own server has none, and the app's server runs as the same user, so
//! the user's home is the one place both know.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::model::NoteTemplate;

/// The bundle identifier of the installed app. A dev build keeps its other data apart, but the
/// owner has one template, so it reads this one too.
const APP_FOLDER: &str = "app.lifefs.desktop";
const FILE_NAME: &str = "note.md.j2";

/// Where the owner's template lives. `None` when the OS reports no home folder.
#[must_use]
pub fn owner_template_path() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    Some(base.data_dir().join(APP_FOLDER).join(FILE_NAME))
}

/// The template the file at `path` gives: the built-in one while the file is absent.
///
/// # Errors
///
/// The read's error when the file exists and cannot be read, or is not UTF-8.
pub fn read_owner_template(path: &Path) -> std::io::Result<NoteTemplate> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(NoteTemplate::Owner(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(NoteTemplate::BuiltIn),
        Err(error) => Err(error),
    }
}
