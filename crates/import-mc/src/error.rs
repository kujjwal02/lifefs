use std::path::PathBuf;

/// Why an import stopped. Messages name paths, fields and counts, never file content or secret
/// values.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{dir} is not an mc backup: it has no {missing}. Make one with `just mc-backup`")]
    BackupLayout { dir: PathBuf, missing: &'static str },
    #[error("{path} is not an absolute path")]
    NotAbsolute { path: PathBuf },
    #[error("{dir} must hold exactly one mc-jobs-<date>.sqlite; found {found:?}")]
    JobsCopyCount { dir: PathBuf, found: Vec<String> },
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is not UTF-8 text")]
    NotUtf8 { path: PathBuf },
    #[error("{dir} holds a file name that is not UTF-8")]
    NotUtf8Name { dir: PathBuf },
    #[error("{path}: {reason}")]
    Baseline { path: PathBuf, reason: String },
    #[error("job store copy {path}: {source}")]
    JobsDb {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("settings.toml {reason}")]
    Settings { reason: String },
    #[error("job store read task stopped: {0}")]
    ReadTask(#[from] tokio::task::JoinError),
    #[error("a record could not be encoded for its digest: {0}")]
    Digest(#[from] serde_json::Error),
    #[error(
        "the last transcript line of mc row {legacy_id}'s note ends past the latest time lifefs stores"
    )]
    NoteTime { legacy_id: i64 },
    #[error("import sink failed: {0}")]
    Sink(Box<dyn std::error::Error + Send + Sync>),
    #[error("import sink returned {found} outcomes for a batch of {expected}")]
    SinkReply { expected: usize, found: usize },
}
