//! Read-only file access. Every error names the path; none holds file content.

use std::path::Path;

use crate::error::ImportError;

/// Entry names in `dir`, sorted, so every run walks files in one order.
pub(crate) async fn names_in(dir: &Path) -> Result<Vec<String>, ImportError> {
    Ok(entries_in(dir)
        .await?
        .into_iter()
        .map(|entry| entry.name)
        .collect())
}

pub(crate) struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    /// Bytes of a file. 0 for a folder.
    pub size_bytes: u64,
}

pub(crate) async fn entries_in(dir: &Path) -> Result<Vec<DirEntry>, ImportError> {
    let read_error = |source| ImportError::Read {
        path: dir.to_owned(),
        source,
    };
    let mut reader = tokio::fs::read_dir(dir).await.map_err(read_error)?;
    let mut entries = Vec::new();
    while let Some(entry) = reader.next_entry().await.map_err(read_error)? {
        let metadata = entry.metadata().await.map_err(read_error)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| ImportError::NotUtf8Name {
                dir: dir.to_owned(),
            })?;
        entries.push(DirEntry {
            name,
            is_dir: metadata.is_dir(),
            size_bytes: if metadata.is_file() {
                metadata.len()
            } else {
                0
            },
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

/// Names of regular files in `dir` that end with `suffix`, sorted.
pub(crate) async fn file_names_ending(
    dir: &Path,
    suffix: &str,
) -> Result<Vec<String>, ImportError> {
    Ok(entries_in(dir)
        .await?
        .into_iter()
        .filter(|entry| !entry.is_dir && entry.name.ends_with(suffix))
        .map(|entry| entry.name)
        .collect())
}

pub(crate) async fn read_text(path: &Path) -> Result<String, ImportError> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|source| ImportError::Read {
            path: path.to_owned(),
            source,
        })?;
    String::from_utf8(bytes).map_err(|_| ImportError::NotUtf8 {
        path: path.to_owned(),
    })
}

pub(crate) async fn exists(path: &Path) -> Result<bool, ImportError> {
    tokio::fs::try_exists(path)
        .await
        .map_err(|source| ImportError::Read {
            path: path.to_owned(),
            source,
        })
}
