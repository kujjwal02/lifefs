//! The host's fragment release pass: while the queue is idle, every `PASS_INTERVAL`, each done
//! call job's folder, and each whose job failed with only its archive or only its
//! spoken-language check unfinished, gets `call_finalize::release_fragments`. The host runs it
//! between jobs, so no step of a job reads the folder meanwhile, and it holds the folder's
//! `finalize.lock` and `archive.lock`, so no Stop cut, archive, restore, purge or erase works in
//! it either. The media purge's delete of every fragment, [`purge_video_fragments`], is here too.
//!
//! Each pass that decides sends a `media_fragments` line, so a release that kept the fragments
//! or gave up shows on the meeting page and in Settings as a refused purge does (decision 128).
//!
//! A job that is not done may still finalize again, and a mux reads every fragment, so its folder
//! is not visited. A job that failed past its finalize never muxes again: its next run reads the
//! saved manifest. A folder with no saved media manifest was never finalized.

use std::path::Path;
use std::time::Duration;

use call_finalize::{FragmentPurgeError, HeldFolder, UnplacedVideo};
use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallKey, CaptureEnd, FragmentsReport, MediaManifest};
use lifefs_media_archive::ArchiveLock;
use lifefs_outbox::Outbox;

use crate::idle_pass::PassClock;
use crate::job::{DesktopJob, Unfinished};
use crate::queue::DesktopJobQueue;
use crate::queue_read::{ListedJob, ListedState};
use crate::stems::capture_span;
use crate::step_record::{MANIFEST_FILE_NAME, saved_record};
use crate::transcribe::enqueue_line;

/// Fragments go about an hour after the finalize, so a pass every 10 minutes is soon enough.
const PASS_INTERVAL: Duration = Duration::from_mins(10);

/// The host's fragment release pass and its clock.
pub(crate) struct FragmentPass {
    clock: PassClock,
}

impl FragmentPass {
    pub(crate) const fn new() -> Self {
        Self {
            clock: PassClock::every(PASS_INTERVAL),
        }
    }

    /// Runs the pass when `PASS_INTERVAL` has passed since the last one. A failure is logged and
    /// leaves the fragments: it must not stop the host.
    pub(crate) fn run_if_due(&mut self, queue: &DesktopJobQueue, outbox: &Outbox) {
        if !self.clock.start_if_due() {
            return;
        }
        let jobs = match queue.list_jobs() {
            Ok(jobs) => jobs,
            Err(error) => {
                log_pass_failed(error.kind());
                return;
            }
        };
        for job in jobs {
            if is_past_finalize(&job.state)
                && let Some(report) = release_folder(&job.folder)
            {
                send_report(&job, report, outbox);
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
                unfinished: Unfinished::ArchiveOnly | Unfinished::SpokenLanguageOnly,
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

/// Runs the release pass on `folder` when it is due and the folder is free. Returns the report
/// of a pass that decided.
fn release_folder(folder: &Path) -> Option<FragmentsReport> {
    if !folder.is_dir() || !call_finalize::is_release_pass_due(folder, Timestamp::now()) {
        return None;
    }
    let manifest = match saved_record::<MediaManifest>(folder, MANIFEST_FILE_NAME) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return None,
        Err(error) => {
            log_pass_failed(error.kind());
            return None;
        }
    };
    // A busy folder is tried at a later pass.
    let held = match HeldFolder::try_take(folder) {
        Ok(Some(held)) => held,
        Ok(None) => return None,
        Err(_) => {
            log_folder_not_held("fragments.folder_hold_failed");
            return None;
        }
    };
    let _archive_lock = match ArchiveLock::take(folder) {
        Ok(lock) => lock,
        Err(lifefs_media_archive::ArchiveError::Busy) => return None,
        Err(error) => {
            log_folder_not_held(error.log_fields().error_kind);
            return None;
        }
    };
    match call_finalize::release_fragments(&held, &manifest, Timestamp::now()) {
        Ok(report) => report,
        Err(error) => {
            log_record_failed(&error);
            None
        }
    }
}

/// Queues the `media_fragments` line of a pass. Its `at` is the capture's end, as on the
/// finalize line, so the server finds the call's media record. A line that cannot be queued is
/// logged: the folder's own record keeps the outcome, and the warning names it.
fn send_report(job: &ListedJob, report: FragmentsReport, outbox: &Outbox) {
    let Ok(call_key) = CallKey::parse(&job.call_key) else {
        log_report_not_sent("fragments.call_key_unreadable");
        return;
    };
    let capture = match capture_span(&job.folder) {
        Ok(capture) => capture,
        Err(error) => {
            log_report_not_sent(error.kind());
            return;
        }
    };
    let reported_at = Timestamp::now();
    let line = CallAudioLine::MediaFragments {
        call_key,
        at: CaptureEnd::of_last_sample(capture.ended_at),
        reported_at,
        report,
    };
    if let Err(error) = enqueue_line(outbox, &line, reported_at) {
        log_report_not_sent(error.kind());
    }
}

fn log_report_not_sent(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "the video fragment report was not queued; Settings does not show this pass"
    );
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

/// Deletes the video fragments of `folder` for a purge of either scope: the purge deletes the
/// call's video, and the fragments are video. `unplaced` says whether the segment folders
/// `call.mp4` does not fully hold go too (decision 126); `manifest` is the manifest the purge
/// verified, which says what `call.mp4` holds. The caller holds the folder's `archive.lock` and
/// has closed its job, so no fragment pass or job run works in it.
///
/// # Errors
///
/// Returns the `FragmentPurgeError` of `call_finalize::purge_fragments`.
pub fn purge_video_fragments(
    folder: &Path,
    manifest: &MediaManifest,
    unplaced: UnplacedVideo,
) -> Result<(), FragmentPurgeError> {
    call_finalize::purge_fragments(folder, manifest, unplaced, Timestamp::now())
}

fn log_record_failed(error: &call_finalize::FinalizeError) {
    tracing::warn!(
        error.kind = "fragments.record_not_written",
        exception.message = %error,
        "the video fragment record was not written; the next pass finds the deleted files gone"
    );
}
