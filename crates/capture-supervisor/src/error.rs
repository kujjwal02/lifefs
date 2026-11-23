//! Why a capture request failed.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("capture in state {state} has no rule for event {event}")]
    InvalidTransition {
        state: &'static str,
        event: &'static str,
    },
    #[error("a capture of this call key is already running")]
    AlreadyCapturing,
    #[error("no capture of this call key is running")]
    NotCapturing,
    #[error("the capture helper is not a file: {0}")]
    HelperMissing(PathBuf),
    #[error("could not create the folder {folder}: {source}")]
    CreateFolder {
        folder: PathBuf,
        source: std::io::Error,
    },
    #[error("could not start the capture thread: {0}")]
    SpawnThread(std::io::Error),
    #[error("the capture thread of this call did not answer")]
    NoAnswer,
    #[error("the segments database failed: {0}")]
    Segments(#[from] rusqlite::Error),
    #[error("could not hold a user Stop's cut in the call folder: {0}")]
    HoldCut(#[from] stem_writer::StemWriterError),
}
