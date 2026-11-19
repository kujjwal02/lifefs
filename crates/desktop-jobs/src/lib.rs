//! The desktop job queue and the work its host runs. One job per finished call folder. The
//! speech-to-text step: each stem's 5-minute windows go through Parakeet, a window Parakeet leaves empty goes to Deepgram
//! through the server proxy, and every window becomes one `TranscriptWindow` line in the outbox.
//! The finalize step muxes `call.mp4`, the diarise step finds the remote stem's speaker turns,
//! and the archive step, when the server says the archive is on, copies the finalized files to
//! Drive with a short-lived token from the server. Each step writes one line.
//!
//! The queue is a SQLite file this crate owns. The app enqueues; the `lifefs-jobs` process runs.

mod archive_step;
mod call_job;
mod diarize_step;
mod drive_grant;
mod engines;
mod error;
mod finalize_step;
mod job;
mod queue;
mod receipt_store;
mod replies;
mod speaker_models;
mod stems;
mod step_record;
mod transcribe;

pub use drive_grant::{DriveConsentProblem, DriveGrantClient};
pub use call_job::run_call_job;
pub use engines::{LocalModel, deepgram_proxy, is_local_model_installed, load_local_model};
pub use error::DesktopJobError;
pub use job::{DesktopJob, DesktopJobEvent, InvalidJobStep, JobFailure, step};
pub use queue::{ClaimedJob, DesktopJobQueue, ListedJob};
pub use speaker_models::{SpeakerModels, SpeakerStep, SpeakerStepSkip};
pub use transcribe::run_call_media;
