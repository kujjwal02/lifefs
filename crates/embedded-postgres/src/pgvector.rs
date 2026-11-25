//! Puts the app's pgvector build into the Postgres install on every start, so a new app version
//! brings its pgvector with it. The migrations create the extension.

use std::path::{Path, PathBuf};

use crate::PgvectorFiles;

const LIBRARY_FILE_NAME: &str = "vector.dylib";
const CONTROL_FILE_NAME: &str = "vector.control";
const SQL_PREFIX: &str = "vector--";

#[derive(Debug, thiserror::Error)]
pub enum PgvectorError {
    #[error("cannot copy {from} into the Postgres install: {source}")]
    Copy {
        from: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot list the pgvector files in {folder}: {source}")]
    List {
        folder: PathBuf,
        source: std::io::Error,
    },
    #[error("{folder} holds no {CONTROL_FILE_NAME} or no {SQL_PREFIX}*.sql script")]
    Incomplete { folder: PathBuf },
}

/// Copies the library into `<install>/lib` and the control file and scripts into
/// `<install>/share/extension`.
///
/// # Errors
///
/// `PgvectorError` when a file is missing or a copy fails.
pub(crate) fn add(files: &PgvectorFiles, installation_dir: &Path) -> Result<(), PgvectorError> {
    let extension_dir = installation_dir.join("share").join("extension");
    let mut extension_files = Vec::new();
    let listing = std::fs::read_dir(&files.sql_dir).map_err(|source| PgvectorError::List {
        folder: files.sql_dir.clone(),
        source,
    })?;
    for entry in listing {
        let entry = entry.map_err(|source| PgvectorError::List {
            folder: files.sql_dir.clone(),
            source,
        })?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_script = name.starts_with(SQL_PREFIX) && name.ends_with(".sql");
        if is_script || name == CONTROL_FILE_NAME {
            extension_files.push(entry.path());
        }
    }
    let has_control = extension_files.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name == CONTROL_FILE_NAME)
    });
    if !has_control || extension_files.len() < 2 {
        return Err(PgvectorError::Incomplete {
            folder: files.sql_dir.clone(),
        });
    }
    replace(
        &files.library,
        &installation_dir.join("lib").join(LIBRARY_FILE_NAME),
    )?;
    for from in extension_files {
        let Some(name) = from.file_name() else {
            continue;
        };
        let to = extension_dir.join(name);
        replace(&from, &to)?;
    }
    Ok(())
}

/// Writes a copy beside `to` and renames it over `to`, so a reader never sees half a file.
fn replace(from: &Path, to: &Path) -> Result<(), PgvectorError> {
    let copy_error = |source| PgvectorError::Copy {
        from: from.to_owned(),
        source,
    };
    let folder = to.parent().unwrap_or_else(|| Path::new("."));
    let staged = tempfile::Builder::new()
        .prefix(".lifefs-pgvector-")
        .tempfile_in(folder)
        .map_err(copy_error)?;
    std::fs::copy(from, staged.path()).map_err(copy_error)?;
    staged
        .persist(to)
        .map(drop)
        .map_err(|error| copy_error(error.error))
}
