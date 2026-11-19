use std::path::PathBuf;

use crate::job::InvalidJobStep;

#[derive(Debug, thiserror::Error)]
pub enum DesktopJobError {
    #[error("the job queue database failed: {0}")]
    Queue(#[from] rusqlite::Error),
    #[error("could not create the folder {path}: {source}")]
    CreateFolder {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the job row {job_id} holds a state this build cannot read: {source}")]
    UnreadableState {
        job_id: i64,
        source: serde_json::Error,
    },
    #[error("the call folder path is not UTF-8: {path}")]
    FolderNotUtf8 { path: PathBuf },
    #[error("the job row {job_id} holds the call key {raw:?}, which is not a call key")]
    UnreadableCallKey { job_id: i64, raw: String },
    #[error(transparent)]
    InvalidStep(#[from] InvalidJobStep),
    #[error("could not read the call's stems: {0}")]
    Stems(#[from] stem_writer::StemWriterError),
    #[error("the call folder {folder} holds no stem audio")]
    NoAudio { folder: PathBuf },
    #[error("could not read {path}: {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    WriteFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("speech-to-text failed: {0}")]
    Speech(#[from] lifefs_stt::SttError),
    #[error("the local speech model could not be loaded: {detail}")]
    LoadModel { detail: String },
    #[error("the outbox refused a line: {0}")]
    Outbox(#[from] lifefs_outbox::OutboxError),
    #[error("could not write a line as JSON: {0}")]
    LineJson(#[source] serde_json::Error),
    #[error("the server URL {raw:?} is not a URL: {source}")]
    ServerUrl {
        raw: String,
        source: url::ParseError,
    },
}
