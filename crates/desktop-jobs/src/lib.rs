//! The desktop job queue and the work its host runs. One job per finished call folder: each
//! stem's 5-minute windows go through Parakeet, a window Parakeet leaves empty goes to Deepgram
//! through the server proxy, and every window becomes one `TranscriptWindow` line in the outbox.
//!
//! The queue is a SQLite file this crate owns. The app enqueues; the `lifefs-jobs` process runs.

mod engines;
mod error;
mod job;
mod queue;
mod replies;
mod stems;
mod transcribe;

pub use engines::{LocalModel, deepgram_proxy, is_local_model_installed, load_local_model};
pub use error::DesktopJobError;
pub use job::{DesktopJob, DesktopJobEvent, InvalidJobStep, JobFailure, step};
pub use queue::{ClaimedJob, DesktopJobQueue};
pub use transcribe::run_call_media;
