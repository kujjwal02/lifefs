//! The cut at a user Stop (decision 101). The app hands the Stop's instant to the supervisor,
//! which holds it in the call folder (`stem_writer::hold_cut`). The call's thread ends every stem
//! file and video segment of the folder there once no helper writes it: at once when none runs,
//! else when the pause or stop that follows the Stop closes the helpers. Every cut holds the
//! folder's finalize lock, so it never shortens a file a call job reads. A cut that finds the
//! folder held or busy, or fails, runs when the call job repairs the folder before its next
//! read; a cut that fails there holds the job for the owner.
//!
//! A segment that opens between the Stop and the pause (a restart after a failure, a wake) is cut
//! too. A resume is noted in the folder before its helper starts, so the resumed media is never
//! cut, even by a Stop from before it that reaches the app later. A Stop or a resume that cannot
//! be written to the folder goes back to the app, which keeps it in the job queue.

use std::path::{Path, PathBuf};

use jiff::Timestamp;

use lifefs_core::CallKey;

use crate::run::{CallRun, Input};
use crate::{CaptureReport, Supervisor, call_start_of_folder};

/// Why a user Stop's cut was not held.
#[derive(Debug, thiserror::Error)]
pub enum StopCutError {
    /// The call key has no capture, or only one that started after the Stop.
    #[error("no capture of this call key recorded at the Stop")]
    NotCapturing,
    /// The Stop is not in `folder`'s `stop_cuts.json`. Keep it where the call job finds it.
    #[error("could not hold a user Stop's cut in the call folder: {source}")]
    Hold {
        folder: PathBuf,
        #[source]
        source: stem_writer::StemWriterError,
    },
}

impl Supervisor {
    /// A user Stop at `at`, by the Mac's clock: every stem file and video segment of the call's
    /// folder ends at `at` once no helper writes it, at once when none runs, else at the pause
    /// or stop that follows. The cut is held in the folder before the call thread hears of it,
    /// so a thread busy with a close still runs it there, and call finalize's repair runs it
    /// when the thread does not. It does not wait for the thread.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture, or only one that started after
    /// the Stop: use [`Supervisor::cut_ended_capture`] with the folder that recorded at the
    /// Stop. Returns `Hold` when the cut cannot be held.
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
        hold(&folder, at)?;
        // A thread that ended leaves the cut to the call job's repair, which runs it before any
        // read. The thread alone knows the resumes the folder does not hold yet.
        inputs.send(Input::RunHeldCut).ok();
        Ok(())
    }

    /// The cut of `call_key`'s folder whose capture already ended: it is held and runs now.
    /// When a call job holds the folder, its next repair runs it. The caller checks first that
    /// the job queue keeps no resume for the folder: the cut would end the media after it.
    ///
    /// # Errors
    ///
    /// Returns `Hold` when the cut cannot be held.
    pub fn cut_ended_capture(
        &self,
        call_key: &CallKey,
        folder: &Path,
        at: Timestamp,
    ) -> Result<(), StopCutError> {
        hold(folder, at)?;
        run_cut(folder, &self.shared.call_log_key.log_id(call_key.as_str()));
        Ok(())
    }
}

impl CallRun {
    /// Runs the cuts the folder holds, if any. No helper writes the folder. While a resume is
    /// not noted in the folder, no cut runs here: the call job runs it after it notes the resume
    /// the app kept.
    pub(crate) fn run_held_cut(&mut self) {
        let folder = self.folder.clone();
        self.unnoted_resumes
            .retain(|at| stem_writer::note_resume(&folder, *at).is_err());
        if self.unnoted_resumes.is_empty() {
            run_cut(&self.folder, &self.log_id);
        } else {
            log_cut_left_for_job(&self.log_id);
        }
    }

    /// Notes the resume in the folder before its helper starts, so no Stop held now or later
    /// cuts the resumed media. A note that fails still resumes: refusing would lose the resumed
    /// media for certain, while the app keeps the resume in the job queue, and the job notes it
    /// before any cut. The app also tells the owner.
    pub(crate) fn note_resume(&mut self) {
        let at = Timestamp::now();
        if let Err(error) = stem_writer::note_resume(&self.folder, at) {
            log_resume_not_noted(&self.log_id, &error.to_string());
            self.unnoted_resumes.push(at);
            self.report(CaptureReport::ResumeNotNoted {
                call_key: self.call_key.clone(),
                folder: self.folder.clone(),
                at,
            });
        }
    }
}

fn hold(folder: &Path, at: Timestamp) -> Result<(), StopCutError> {
    stem_writer::hold_cut(folder, at).map_err(|source| StopCutError::Hold {
        folder: folder.to_path_buf(),
        source,
    })
}

/// Ends the stems and the video of `folder` at each cut it holds, under the folder's finalize
/// lock. A cut that fails, or finds the folder held or busy, runs at the call job's repair,
/// which holds the job until it runs.
fn run_cut(folder: &Path, log_id: &str) {
    let _held = match call_finalize::try_hold_folder(folder) {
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

fn log_cut_busy(log_id: &str, media: &'static str) {
    tracing::warn!(
        call.id = %log_id,
        cut.media = media,
        "a Stop's cut found the call folder busy; call finalize's repair runs it"
    );
}

fn log_cut_left_for_job(log_id: &str) {
    tracing::info!(
        call.id = %log_id,
        "a Stop's cut is left to the call job, which runs it before its next read"
    );
}

fn log_resume_not_noted(log_id: &str, message: &str) {
    tracing::error!(
        call.id = %log_id,
        exception.message = %message,
        "a resume was not noted in the call folder; the app keeps it in the job queue"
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
