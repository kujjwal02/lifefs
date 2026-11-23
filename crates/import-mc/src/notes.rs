//! Where an mc row's note is: its `note_path` from mc's job store in the backup, under mc's vault
//! folder. The import reads the note for its transcript and records nothing about the file:
//! lifefs never writes, moves or deletes mc's notes (decisions 99 and 101).

use std::path::{Component, Path};

use crate::files;
use crate::jobs_db::McRow;
use crate::meetings::RowFault;
use crate::report::ProblemKind;

/// The row's note, by what is on disk now.
pub(crate) enum McNote {
    /// The file exists, at this `/`-separated path under the vault.
    OnDisk { note_path: String },
    /// mc recorded a note, and the file is gone: the user deleted or moved it.
    Deleted,
}

/// `None` for a row with no note. The only disk read is whether the note file exists.
pub(crate) async fn mc_note(row: &McRow, vault_dir: &Path) -> Result<Option<McNote>, RowFault> {
    let Some(absolute) = row.note_path.as_deref().map(Path::new) else {
        return Ok(None);
    };
    let note_path = vault_relative(absolute, vault_dir)
        .ok_or(RowFault::Problem(ProblemKind::NoteOutsideVault))?;
    if files::exists(absolute).await.map_err(RowFault::Fatal)? {
        Ok(Some(McNote::OnDisk { note_path }))
    } else {
        Ok(Some(McNote::Deleted))
    }
}

/// `/`-separated path under the vault, or `None` when the note lies outside it. `strip_prefix`
/// compares components only, so a `..` or `.` after the vault prefix is refused here: the
/// transcript read joins the result to the vault folder.
fn vault_relative(absolute: &Path, vault_dir: &Path) -> Option<String> {
    let relative = absolute.strip_prefix(vault_dir).ok()?;
    let parts: Option<Vec<&str>> = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str(),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect();
    let parts = parts?;
    (!parts.is_empty()).then(|| parts.join("/"))
}
