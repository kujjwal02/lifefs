//! The cut at a user Stop (decision 104). The app hands the Stop's instant to the supervisor,
//! which holds it in the call folder (`stem_writer::hold_cut`). The call's thread ends every stem
//! file of the folder there once no helper writes it: at once when none runs, else when the
//! pause or stop that follows the Stop closes the helper. A cut that finds the folder busy, or
//! fails, runs at the folder's next repair, which the call job runs before it reads the audio,
//! so the segment close owns the files' ends and every later reader (speech to text, the mix,
//! diarization, the archive) gets the cut files.
//!
//! A segment that opens between the Stop and the pause (a restart after a failure, a wake) is cut
//! too. A resume is noted in the folder before its helper starts, so the resumed audio is never
//! cut, even by a Stop from before it that reaches the app later. Video is not cut.

use std::path::Path;

use jiff::Timestamp;

use lifefs_core::CallKey;

use crate::run::{CallRun, Request};
use crate::{ANSWER_MARGIN, CaptureError, Supervisor, call_start_of_folder};

impl Supervisor {
    /// A user Stop at `at`, by the Mac's clock: every stem file of the call's folder ends at
    /// `at` once no helper writes it, at once when none runs, else at the pause or stop that
    /// follows. The cut is held in the folder before the call thread hears of it, so a thread
    /// busy with a close still runs it there, and the call job's repair runs it when the thread
    /// does not.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture, or only one that started after
    /// the Stop: use [`cut_ended_capture`] with the folder that recorded at the Stop. Returns
    /// `HoldCut` when the cut cannot be held, or `NoAnswer` when the thread did not answer: the
    /// cut is held, and the next close or repair runs it.
    pub fn cut(&self, call_key: &CallKey, at: Timestamp) -> Result<(), CaptureError> {
        let folder = self
            .calls()
            .get(call_key)
            .map(|call| call.folder.clone())
            .ok_or(CaptureError::NotCapturing)?;
        // A capture that started after the Stop is a later one's: the capture at the Stop ended.
        let started_after_stop = folder
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(call_start_of_folder)
            .is_some_and(|started_at| at < started_at);
        if started_after_stop {
            return Err(CaptureError::NotCapturing);
        }
        stem_writer::hold_cut(&folder, at)?;
        self.ask(call_key, Request::RunHeldCut, ANSWER_MARGIN)
    }
}

/// The cut of a folder whose capture already ended: it is held and runs now. When a repair
/// holds the folder, the call job's repair runs it.
///
/// # Errors
///
/// Returns `HoldCut` when the cut cannot be held.
pub fn cut_ended_capture(folder: &Path, at: Timestamp) -> Result<(), CaptureError> {
    stem_writer::hold_cut(folder, at)?;
    run_cut(folder);
    Ok(())
}

impl CallRun {
    /// Runs the cuts the folder holds, if any. No helper writes the folder.
    pub(crate) fn run_held_cut(&self) {
        run_cut(&self.folder);
    }

    /// Notes the resume in the folder before its helper starts, so no Stop held now or later
    /// cuts the resumed stems.
    pub(crate) fn note_resume(&self) {
        if let Err(error) = stem_writer::note_resume(&self.folder, Timestamp::now()) {
            tracing::error!(
                exception.message = %error,
                "a resume was not noted in the call folder; a later cut may end the resumed audio"
            );
        }
    }
}

/// Ends the stems of `folder` at each cut it holds. A cut that fails, or finds the folder busy,
/// runs at the next close or repair.
fn run_cut(folder: &Path) {
    match stem_writer::run_held_cuts(folder) {
        Ok(stem_writer::FolderCut::Busy) => {
            tracing::warn!("a Stop's cut found the call folder busy; the next repair runs it");
        }
        Ok(stem_writer::FolderCut::Clean | stem_writer::FolderCut::Cut) => {}
        Err(error) => log_cut_failed(&error.to_string()),
    }
}

fn log_cut_failed(message: &str) {
    tracing::warn!(
        exception.message = %message,
        "a Stop's cut did not run; the next close or repair runs it"
    );
}
