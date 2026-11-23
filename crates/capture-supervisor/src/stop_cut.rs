//! The cut at a user Stop (decision 104). The app hands the Stop's instant to the supervisor,
//! which holds it in the call folder (`stem_writer::hold_mark`). The call's thread ends every
//! stem file and video segment of the folder there once no helper writes it: at once when none
//! runs, else when the pause or stop that follows the Stop closes the helpers. Every cut holds the
//! folder (`stem_writer::HeldFolder`), so it never shortens a file a call job reads. A cut that
//! finds the folder held or busy, or fails, runs when the call job repairs the folder before its
//! next read; a cut that fails there holds the job for the owner.
//!
//! A segment that opens between the Stop and the pause (a restart after a failure, a wake) is cut
//! too. A resume is noted in the folder before its helper starts, so the resumed media is never
//! cut, even by a Stop from before it that reaches the app later. A Stop or a resume the folder
//! does not take is kept in [`KeptMarks`] before anything else happens, and no cut of the
//! folder runs here while a kept mark waits: the call job moves the marks into the folder, then
//! cuts.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::CallKey;
use stem_writer::{HeldFolder, StopMark};

use crate::run::{CallRun, Input, Shared};
use crate::{CaptureReport, Supervisor, call_start_of_folder};

/// Where a Stop or a resume the call folder did not take is kept, on disk, until the call job
/// moves it into the folder. The app gives the job queue: a trait, since this crate must not
/// depend on the job crate. An error is the store's `error.kind`, which is only logged, so a
/// static name carries all a caller uses.
pub trait KeptMarks: Send + Sync {
    /// Keeps `mark` at `at` for `folder`.
    ///
    /// # Errors
    ///
    /// The store's error kind when it did not keep the mark.
    fn keep(&self, folder: &Path, mark: StopMark, at: Timestamp) -> Result<(), &'static str>;

    /// Whether `folder` has a kept mark the job has not moved into it yet.
    ///
    /// # Errors
    ///
    /// The store's error kind when it cannot tell.
    fn has_kept(&self, folder: &Path) -> Result<bool, &'static str>;
}

/// Why a user Stop's cut was not held.
#[derive(Debug, thiserror::Error)]
pub enum StopCutError {
    /// The call key has no capture, or only one that started after the Stop.
    #[error("no capture of this call key recorded at the Stop")]
    NotCapturing,
}

impl Supervisor {
    /// A user Stop at `at`, by the Mac's clock: every stem file and video segment of the call's
    /// folder ends at `at` once no helper writes it, at once when none runs, else at the pause
    /// or stop that follows. The Stop is held in the folder, or kept for the call job, before
    /// the call thread hears of it, so a thread that ended leaves the cut to the job. It does not
    /// wait for the thread.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture, or only one that started after
    /// the Stop: use [`Supervisor::cut_ended_capture`] with the folder that recorded at the
    /// Stop.
    pub fn cut(&self, call_key: &CallKey, at: Timestamp) -> Result<(), StopCutError> {
        let (folder, inputs) = self
            .calls()
            .get(call_key)
            .map(|call| (call.folder.clone(), call.inputs.clone()))
            .ok_or(StopCutError::NotCapturing)?;
        // A capture that started after the Stop is a later one's: the capture at the Stop ended.
        let started_after_stop = folder
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(call_start_of_folder)
            .is_some_and(|started_at| at < started_at);
        if started_after_stop {
            return Err(StopCutError::NotCapturing);
        }
        let log_id = self.shared.call_log_key.log_id(call_key.as_str());
        hold_mark(&self.shared, call_key, &log_id, &folder, StopMark::Stop, at);
        // A thread that ended leaves the cut to the call job's repair, which runs it before any
        // read.
        inputs.send(Input::RunHeldCut).ok();
        Ok(())
    }

    /// The cut of `call_key`'s folder whose capture already ended: it is held and runs now.
    /// When a call job holds the folder, or a kept mark waits for it, the job's next repair
    /// runs it.
    pub fn cut_ended_capture(&self, call_key: &CallKey, folder: &Path, at: Timestamp) {
        let log_id = self.shared.call_log_key.log_id(call_key.as_str());
        hold_mark(&self.shared, call_key, &log_id, folder, StopMark::Stop, at);
        run_cut(&self.shared, folder, &log_id);
    }

    /// The Stops and resumes neither their folder nor [`KeptMarks`] took, since the last call.
    /// A Stop of these is not cut, and a Stop before a resume of these cuts the resumed media,
    /// so the app tells the owner of each. It reads them at each `MarksNotKept` report, and
    /// after reports were dropped.
    #[must_use]
    pub fn take_unkept_marks(&self) -> Vec<(CallKey, StopMark)> {
        std::mem::take(
            &mut *self
                .shared
                .unkept_marks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl CallRun {
    /// Runs the cuts the folder holds, if any. No helper writes the folder.
    pub(crate) fn run_held_cut(&self) {
        run_cut(&self.shared, &self.folder, &self.log_id);
    }

    /// Notes the resume in the folder before its helper starts, so no Stop held now or later
    /// cuts the resumed media. A note that fails still resumes: refusing would lose the resumed
    /// media for certain, while the kept resume loses nothing.
    pub(crate) fn note_resume(&self) {
        hold_mark(
            &self.shared,
            &self.call_key,
            &self.log_id,
            &self.folder,
            StopMark::Resume,
            Timestamp::now(),
        );
    }
}

/// Writes `mark` to the folder's `stop_cuts.json`, or else keeps it for the call job, or else
/// keeps it in memory for the app's notice.
fn hold_mark(
    shared: &Shared,
    call_key: &CallKey,
    log_id: &str,
    folder: &Path,
    mark: StopMark,
    at: Timestamp,
) {
    let Err(error) = stem_writer::hold_mark(folder, mark, at) else {
        return;
    };
    log_mark_not_held(log_id, mark_name(mark), &error.to_string());
    let report = match shared.kept_marks.keep(folder, mark, at) {
        Ok(()) => CaptureReport::MarkKeptForJob {
            call_key: call_key.clone(),
            mark,
        },
        Err(kind) => {
            log_mark_not_kept(log_id, kind);
            // Kept here until the app takes it, so a dropped report loses no notice.
            shared
                .unkept_marks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((call_key.clone(), mark));
            CaptureReport::MarksNotKept
        }
    };
    // No receiver is not an error: the app may not listen yet, and takes the unkept marks later.
    shared.reports.send(report).ok();
}

/// Ends the stems and the video of `folder` at each cut it holds, while it holds the folder. A
/// cut that fails, finds the folder held or busy, or waits on a kept mark, runs at the call
/// job's repair, which holds the job until it runs.
fn run_cut(shared: &Shared, folder: &Path, log_id: &str) {
    // Most closes hold no cut.
    if stem_writer::held_cuts(folder).is_ok_and(|held| held.is_empty()) {
        return;
    }
    match shared.kept_marks.has_kept(folder) {
        Ok(false) => {}
        // A kept resume is not in the folder yet, and a cut now would end the media after it.
        Ok(true) => return log_cut_left_for_job(log_id),
        Err(kind) => return log_mark_not_kept(log_id, kind),
    }
    let _held = match HeldFolder::try_take(folder) {
        Ok(Some(held)) => held,
        Ok(None) => return log_cut_left_for_job(log_id),
        Err(error) => return log_cut_failed(log_id, "folder", &error.to_string()),
    };
    match stem_writer::run_held_cuts(folder) {
        Ok(stem_writer::FolderCut::Busy) => log_cut_busy(log_id, "stems"),
        Ok(stem_writer::FolderCut::Clean | stem_writer::FolderCut::Cut) => {}
        Err(error) => log_cut_failed(log_id, "stems", &error.to_string()),
    }
    match video_capture::run_held_cuts(folder) {
        Ok(video_capture::VideoFolderCut::Busy) => log_cut_busy(log_id, "video"),
        Ok(video_capture::VideoFolderCut::Clean | video_capture::VideoFolderCut::Cut) => {}
        Err(error) => log_cut_failed(log_id, "video", &error.to_string()),
    }
}

const fn mark_name(mark: StopMark) -> &'static str {
    match mark {
        StopMark::Stop => "stop",
        StopMark::Resume => "resume",
    }
}

fn log_mark_not_held(log_id: &str, mark: &'static str, message: &str) {
    tracing::error!(
        call.id = %log_id,
        cut.mark = mark,
        exception.message = %message,
        "a Stop or resume was not written to the call folder"
    );
}

fn log_mark_not_kept(log_id: &str, kind: &'static str) {
    tracing::error!(
        call.id = %log_id,
        error.kind = kind,
        "the job queue did not keep or read a Stop or resume; the call job runs the cut"
    );
}

fn log_cut_left_for_job(log_id: &str) {
    tracing::info!(
        call.id = %log_id,
        "a Stop's cut is left to the call job, which runs it before its next read"
    );
}

fn log_cut_busy(log_id: &str, media: &'static str) {
    tracing::warn!(
        call.id = %log_id,
        cut.media = media,
        "a Stop's cut found the call folder busy; the call job's repair runs it"
    );
}

fn log_cut_failed(log_id: &str, media: &'static str, message: &str) {
    tracing::error!(
        call.id = %log_id,
        cut.media = media,
        exception.message = %message,
        "a Stop's cut did not run; the call job waits for it and alerts the owner"
    );
}
