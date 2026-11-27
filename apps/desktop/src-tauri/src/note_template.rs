//! The owner's note template row in Settings, Notes (decision 116). The file has one fixed place,
//! which the server reads at each render through the same projector function, so no setting holds
//! its path. Open writes the built-in template there on first use, then opens it in the default
//! text editor. The row checks the file as the server will: a template that fails gives notes the
//! built-in layout, and the row shows the owner why. A server on another machine reads that
//! machine's file, so the row then says so and opens nothing.

use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use lifefs_projector::{
    BUILT_IN_TEMPLATE, NoteTemplate, check_template, owner_template_path, read_owner_template,
};
use serde::Serialize;
use tauri::State;

use crate::commands::CommandError;
use crate::io_failure::io_failure;
use crate::server_choice::LaunchedServer;
use crate::server_source::ServerMachine;

/// What notes render with now.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoteTemplateUse {
    /// No file yet: notes use the built-in template.
    BuiltIn,
    /// The owner's file parses, and notes use it.
    Owner,
    /// The owner's file fails, so notes use the built-in template.
    Broken { error: String },
}

/// The template row: the file's place and what notes render with.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoteTemplateRow {
    /// The server runs on this Mac and reads this file.
    ThisMac {
        path: String,
        template_use: NoteTemplateUse,
    },
    /// The server runs on another machine and reads the template file there.
    OtherMachine,
}

/// Reads the owner's template file and checks it as a render will.
///
/// # Errors
///
/// A `CommandError` when the OS reports no home folder.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn note_template_row(
    server: State<'_, LaunchedServer>,
) -> Result<NoteTemplateRow, CommandError> {
    match server.machine() {
        ServerMachine::ThisMac => {}
        ServerMachine::Other => return Ok(NoteTemplateRow::OtherMachine),
    }
    let path = template_path()?;
    let template_use = match read_owner_template(&path) {
        Ok(NoteTemplate::BuiltIn) => NoteTemplateUse::BuiltIn,
        Ok(NoteTemplate::Owner(text)) => match check_template(&text) {
            Ok(()) => NoteTemplateUse::Owner,
            Err(error) => NoteTemplateUse::Broken {
                error: error.to_string(),
            },
        },
        Err(error) => NoteTemplateUse::Broken {
            error: format!("The file cannot be read: {error}"),
        },
    };
    Ok(NoteTemplateRow::ThisMac {
        path: path.display().to_string(),
        template_use,
    })
}

/// Opens the owner's template in the default text editor, first writing the built-in template
/// there when no file exists.
///
/// # Errors
///
/// A `CommandError` when the server reads another machine's file, or when the file cannot be
/// written or the editor does not open.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn open_note_template(server: State<'_, LaunchedServer>) -> Result<(), CommandError> {
    match server.machine() {
        ServerMachine::ThisMac => {}
        ServerMachine::Other => {
            return Err(CommandError::new(
                "The server runs on another machine and reads the template file there.",
            ));
        }
    }
    let path = template_path()?;
    create_from_built_in(&path).map_err(|error| {
        tracing::warn!(
            error.kind = "note_template.create_failed",
            error.type = io_failure(error.kind()),
            "the note template file could not be written"
        );
        CommandError::new(format!(
            "The template file could not be written: {}.",
            error.kind()
        ))
    })?;
    open_in_text_editor(&path).map_err(|error| {
        tracing::warn!(
            error.kind = "note_template.open_failed",
            error.type = io_failure(error.kind()),
            "the text editor did not open the note template"
        );
        CommandError::new(format!(
            "The text editor did not open the template: {}.",
            error.kind()
        ))
    })
}

fn template_path() -> Result<PathBuf, CommandError> {
    owner_template_path()
        .ok_or_else(|| CommandError::new("The OS reports no home folder, so there is no template."))
}

/// Writes the built-in template unless a file is there. `create_new` never replaces the owner's.
fn create_from_built_in(path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(BUILT_IN_TEMPLATE.as_bytes())?;
            file.sync_all()
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

// The opener opens a file in the app its type names, and macOS names none for `.j2`. `open -t`
// takes the default text editor.
fn open_in_text_editor(path: &Path) -> std::io::Result<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-t")
        .arg(path)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("open -t failed"))
    }
}
