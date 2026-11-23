//! The cut at a user Stop (decision 101). The app hands the Stop's instant to the supervisor,
//! which holds it in the call folder (`stem_writer::hold_cut`). The call's thread ends every stem
//! file of the folder there once no helper writes it: at once when none runs, else when the
//! pause or stop that follows the Stop closes the helper. A cut that finds the folder busy, or
//! fails, runs at the folder's next repair, which the call job runs before it reads the audio,
//! so the segment close owns the files' ends and every later reader (speech to text, the mix,
//! diarization, the archive) gets the cut files.
//!
//! The cut stays open while a helper may start again on its own (a restart after a failure, a
//! wake), so a segment that opens between the Stop and the pause is cut too. A resume closes it
//! first, so the resumed audio is never cut. Video is not cut.

use std::path::Path;

use jiff::Timestamp;

use lifefs_core::CallKey;

use crate::lifecycle::CaptureProcess;
use crate::run::{CallRun, Request};
use crate::{ANSWER_MARGIN, CaptureError, Supervisor, call_start_of_folder};

/// Whether a segment may still open in the folder after the cut ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutHold {
    /// No helper starts again without a resume: the cut closes, and later segments are kept.
    Close,
    /// A helper may open a segment on its own: the cut stays open, and the next close cuts it.
    Keep,
}

impl CutHold {
    /// After a close, or with no helper, in `state`.
    pub(crate) const fn in_state(state: CaptureProcess) -> Self {
        match state {
            CaptureProcess::Idle
            | CaptureProcess::Pausing
            | CaptureProcess::Paused
            | CaptureProcess::Stopping
            | CaptureProcess::Failed => Self::Close,
            CaptureProcess::Spawning { .. }
            | CaptureProcess::Recording
            | CaptureProcess::Asleep { .. }
            | CaptureProcess::Restarting { .. } => Self::Keep,
        }
    }
}

impl Supervisor {
    /// A user Stop at `at`, by the Mac's clock: every stem file of the call's folder ends at
    /// `at` once no helper writes it, at once when none runs, else at the pause or stop that
    /// follows. The cut is held in the folder before the call thread hears of it, so a thread
    /// busy with a close still runs it there, and the call job's repair runs it when the thread
    /// does not. The earliest Stop held for the open cut wins.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture, or only one that started after
    /// the Stop (use [`cut_ended_capture`] with the folder that recorded at the Stop), `HoldCut` when the cut cannot be held, or `NoAnswer` when the thread did not
    /// answer: the cut is held, and the next close or repair runs it.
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

/// The cut of a folder whose capture already ended: it is held, closed and runs now. When a
/// repair holds the folder, the call job's repair runs it.
///
/// # Errors
///
/// Returns `HoldCut` when the cut cannot be held.
pub fn cut_ended_capture(folder: &Path, at: Timestamp) -> Result<(), CaptureError> {
    stem_writer::hold_cut(folder, at)?;
    stem_writer::close_held_cuts(folder, Timestamp::now())?;
    run_cut(folder);
    Ok(())
}

impl CallRun {
    /// Runs the cuts the folder holds, if any. The helper is gone.
    pub(crate) fn run_held_cut(&self, hold: CutHold) {
        match hold {
            CutHold::Keep => {}
            CutHold::Close => {
                if let Err(error) = stem_writer::close_held_cuts(&self.folder, Timestamp::now()) {
                    log_cut_failed(&error.to_string());
                }
            }
        }
        run_cut(&self.folder);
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
