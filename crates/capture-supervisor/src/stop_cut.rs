//! The cut at a user Stop (decision 101). The app hands the Stop's instant to the supervisor,
//! which holds it in the call folder (`stem_writer::hold_cut`). The call's thread ends every stem
//! file and video segment of the folder there once no helper writes it: at once when none runs,
//! else when the pause or stop that follows the Stop closes the helpers. A cut that finds the
//! folder busy, or fails, runs when call finalize repairs the folder, which the call job does
//! before any step reads it; a cut that fails there holds the job for the owner.
//!
//! A segment that opens between the Stop and the pause (a restart after a failure, a wake) is cut
//! too. A resume is noted in the folder before its helper starts, so the resumed media is never
//! cut, even by a Stop from before it that reaches the app later.

use std::path::Path;

use jiff::Timestamp;

use lifefs_core::CallKey;

use crate::run::{CallRun, Input};
use crate::{Supervisor, call_start_of_folder};

/// Why a user Stop's cut was not held.
#[derive(Debug, thiserror::Error)]
pub enum StopCutError {
    /// The call key has no capture, or only one that started after the Stop.
    #[error("no capture of this call key recorded at the Stop")]
    NotCapturing,
    #[error("could not hold a user Stop's cut in the call folder: {0}")]
    Hold(#[source] stem_writer::StemWriterError),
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
        stem_writer::hold_cut(&folder, at).map_err(StopCutError::Hold)?;
        if inputs.send(Input::RunHeldCut).is_err() {
            // The thread ended, and its helpers with it.
            run_cut(&folder, &self.shared.call_log_key.log_id(call_key.as_str()));
        }
        Ok(())
    }

    /// The cut of `call_key`'s folder whose capture already ended: it is held and runs now.
    /// When a repair holds the folder, call finalize's repair runs it.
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
        stem_writer::hold_cut(folder, at).map_err(StopCutError::Hold)?;
        run_cut(folder, &self.shared.call_log_key.log_id(call_key.as_str()));
        Ok(())
    }
}

impl CallRun {
    /// Runs the cuts the folder holds, if any. No helper writes the folder.
    pub(crate) fn run_held_cut(&self) {
        run_cut(&self.folder, &self.log_id);
    }

    /// Notes the resume in the folder before its helper starts, so no Stop held now or later
    /// cuts the resumed media.
    pub(crate) fn note_resume(&self) {
        if let Err(error) = stem_writer::note_resume(&self.folder, Timestamp::now()) {
            tracing::error!(
                call.id = %self.log_id,
                exception.message = %error,
                "a resume was not noted in the call folder; a later cut may end the resumed media"
            );
        }
    }
}

/// Ends the stems and the video of `folder` at each cut it holds. A cut that fails, or finds
/// the folder busy, runs at call finalize's repair, which holds the call job until it runs.
fn run_cut(folder: &Path, log_id: &str) {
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

fn log_cut_failed(log_id: &str, media: &'static str, message: &str) {
    tracing::error!(
        call.id = %log_id,
        cut.media = media,
        exception.message = %message,
        "a Stop's cut did not run; the call job waits for it and alerts the owner"
    );
}
