//! The desktop job queue and the work its host runs. One job per finished call folder: repair,
//! speech-to-text, finalize, diarise, then the archive when the server says it is on and no
//! call records on this Mac. Each step
//! writes one kind of line to the outbox and leaves a record in the call folder.
//!
//! The speech-to-text step runs only for a call with no caption line (decision 151). It picks its
//! route from the call language and `transcription.provider`: Parakeet on the Mac alone for
//! `local`; for `deepgram`, Parakeet with Deepgram for a window Parakeet leaves empty, or
//! Deepgram for every window with speech when Parakeet does not cover the language. Deepgram is
//! reached through the server's proxy.
//!
//! The queue is a SQLite file this crate owns. The app enqueues and lists; the `lifefs-jobs`
//! process runs.

mod archive_step;
mod archive_sweep;
mod call_captions;
mod call_job;
mod diarize_step;
mod drive_grant;
mod engines;
mod erase_gate;
mod error;
mod failure;
mod finalize_step;
mod fragment_pass;
mod host;
mod host_lock;
mod idle_pass;
mod job;
mod job_history;
mod job_transitions;
mod language;
mod live_call;
mod owner_alerts;
mod purge_gate;
mod purged_fragments;
mod queue;
mod queue_read;
mod restore_gate;
mod server_failure;
mod speaker_models;
mod speech_need;
mod stems;
mod step_record;
mod stop_marks;
mod transcribe;

pub use call_finalize::{FragmentPurgeError, UnplacedVideo};
pub use diarize_step::{VoiceErase, erase_diarized_voices};
pub use drive_grant::DriveConsentProblem;
pub use erase_gate::{EraseRefusal, JobRow};
pub use error::DesktopJobError;
pub use fragment_pass::purge_video_fragments;
pub use host::{AppLink, HostOptions, run_host};
pub use job::{
    ArchiveRun, DesktopJob, DesktopJobId, InvalidJobStep, JobFailure, JobStep, OwnerAction,
    Unfinished,
};
pub use job_history::{JobTransition, read_job_history};
pub use language::{NextCallRoute, SpeechRoute, next_call_route};
pub use owner_alerts::{AnnouncedAlert, OwnerAlert};
pub use purge_gate::{ArchiveCheck, DriveRefusal, PurgeLeaves, PurgeRefusal, refuse_landed_copy};
pub use purged_fragments::{
    FragmentsPlan, FragmentsStay, PlannedDelete, delete_planned_fragments, plan_purged_fragments,
};
pub use queue::DesktopJobQueue;
pub use queue_read::{ListedJob, ListedState};
pub use restore_gate::RestoreRefusal;
pub use speaker_models::{SpeakerStep, SpeakerStepSkip};
pub use step_record::delete_job_records;
pub use stop_marks::MarkKeeping;
