//! The host's fragment release pass: while the queue is idle, every `PASS_INTERVAL`, each done
//! call job's folder, and each whose job failed with only its archive or only its
//! spoken-language check unfinished, gets `call_finalize::release_fragments`. The host runs it
//! between jobs, so no step of a job reads the folder meanwhile, and it holds the folder's
//! `finalize.lock` and `archive.lock`, so no Stop cut, archive, restore, purge or erase works in
//! it either. The media purge's delete of every fragment, [`purge_video_fragments`], is here too.
//!
//! A job that is not done may still finalize again, and a mux reads every fragment, so its folder
//! is not visited. A job that failed past its finalize never muxes again: its next run reads the
//! saved manifest. A folder with no saved media manifest was never finalized.

use std::path::Path;
use std::time::{Duration, Instant};

use call_finalize::{FragmentPurgeError, HeldFolder};
use jiff::Timestamp;
use lifefs_core::MediaManifest;
use lifefs_media_archive::ArchiveLock;

use crate::job::DesktopJob;
use crate::queue::DesktopJobQueue;
use crate::queue_read::ListedState;
use crate::step_record::{MANIFEST_FILE_NAME, saved_record};

/// Fragments go about an hour after the finalize, so a pass every 10 minutes is soon enough.
const PASS_INTERVAL: Duration = Duration::from_mins(10);

/// When the host last ran the pass.
pub(crate) struct FragmentPass {
    last_run: Option<Instant>,
}

impl FragmentPass {
    pub(crate) const fn new() -> Self {
        Self { last_run: None }
    }

    /// Runs the pass when `PASS_INTERVAL` has passed since the last one. A failure is logged and
    /// leaves the fragments: it must not stop the host.
    pub(crate) fn run_if_due(&mut self, queue: &DesktopJobQueue) {
        if self
            .last_run
            .is_some_and(|last_run| last_run.elapsed() < PASS_INTERVAL)
        {
            return;
        }
        self.last_run = Some(Instant::now());
        let jobs = match queue.list_jobs() {
            Ok(jobs) => jobs,
            Err(error) => {
                log_pass_failed(error.kind());
                return;
            }
        };
        for job in jobs {
            if is_past_finalize(&job.state) {
                release_folder(&job.folder);
            }
        }
    }
}

/// Whether the job can never finalize its folder again.
const fn is_past_finalize(state: &ListedState) -> bool {
    match state {
        ListedState::Readable(
            DesktopJob::Done { .. }
            | DesktopJob::Failed {
                unfinished: Unfinished::ArchiveOnly,
                ..
            },
        ) => true,
        ListedState::Readable(
            DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Failed {
                unfinished: Unfinished::EarlierStep,
                ..
            },
        )
        | ListedState::Unreadable => false,
    }
}

fn release_folder(folder: &Path) {
    if !folder.is_dir() || !call_finalize::is_release_pass_due(folder, Timestamp::now()) {
        return;
    }
    let manifest = match saved_record::<MediaManifest>(folder, MANIFEST_FILE_NAME) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return,
        Err(error) => {
            log_pass_failed(error.kind());
            return;
        }
    };
    // A busy folder is tried at a later pass.
    let held = match HeldFolder::try_take(folder) {
        Ok(Some(held)) => held,
        Ok(None) => return,
        Err(_) => {
            log_folder_not_held("fragments.folder_hold_failed");
            return;
        }
    };
    let _archive_lock = match ArchiveLock::take(folder) {
        Ok(lock) => lock,
        Err(lifefs_media_archive::ArchiveError::Busy) => return,
        Err(error) => {
            log_folder_not_held(error.log_fields().error_kind);
            return;
        }
    };
    if let Err(error) = call_finalize::release_fragments(&held, &manifest, Timestamp::now()) {
        log_record_failed(&error);
    }
}

fn log_pass_failed(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "the video fragment pass could not read a job or a record"
    );
}

fn log_folder_not_held(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "the video fragment pass could not hold a call folder"
    );
}

/// Deletes every video fragment of `folder`, held by `call.mp4` or not, for a purge of either
/// scope: the purge deletes the call's video, and the fragments are video. The caller holds the
/// folder's `archive.lock` and has closed its job, so no fragment pass or job run works in it.
///
/// # Errors
///
/// Returns the `FragmentPurgeError` of `call_finalize::purge_fragments`.
pub fn purge_video_fragments(folder: &Path) -> Result<(), FragmentPurgeError> {
    call_finalize::purge_fragments(folder, Timestamp::now())
}

fn log_record_failed(error: &call_finalize::FinalizeError) {
    tracing::warn!(
        error.kind = "fragments.record_not_written",
        exception.message = %error,
        "the video fragment record was not written; the next pass finds the deleted files gone"
    );
}
