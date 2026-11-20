use std::path::PathBuf;

/// Why a note was not rendered or written.
#[derive(Debug, thiserror::Error)]
pub enum ProjectorError {
    #[error("could not render the note template: {0}")]
    Template(#[from] minijinja::Error),
    #[error("could not write the note frontmatter: {0}")]
    Frontmatter(String),
    /// The user edited text lifefs owns, or the note changed during the write. The note on disk is
    /// untouched.
    #[error("{path}: {reason}")]
    NoteEdited { path: PathBuf, reason: String },
    /// The template's markers do not pair up.
    #[error("the note template: {0}")]
    TemplateMarkers(String),
    /// Both the plain name and the name with the meeting id are taken by other files.
    #[error("no free note path in {folder} for {file_name}")]
    NoteNameTaken { folder: PathBuf, file_name: String },
    #[error("could not read {path}: {source}")]
    ReadNote {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    WriteNote {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not delete {path}: {source}")]
    EraseNote {
        path: PathBuf,
        source: std::io::Error,
    },
}
