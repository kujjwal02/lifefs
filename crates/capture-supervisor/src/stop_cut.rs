//! The cut at a user Stop (decision 101). The app hands the Stop's instant to the supervisor,
//! which holds it in `capture_cuts`. The call's thread ends every stem file of the folder there
//! once no helper writes it: at once when none runs, else when the pause or stop that follows
//! the Stop closes the helper. The segment close owns the files' ends, so the cut is one step
//! there, and every later reader (speech to text, the mix, diarization, the archive) gets the
//! cut files.
//!
//! The cut stays held while a helper may start again on its own (a restart after a failure, a
//! wake), so a segment that opens between the Stop and the pause is cut too. Video is not cut.

use std::path::Path;

use jiff::Timestamp;

use lifefs_core::CallKey;

use crate::lifecycle::CaptureProcess;
use crate::run::{CallRun, Request};
use crate::segments::SegmentStore;
use crate::{ANSWER_MARGIN, CaptureError, Supervisor};

/// Whether the folder still owes its cut after it ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutHold {
    /// No helper starts again without a resume, so the cut is done.
    Release,
    /// A helper may open a segment on its own: the next close cuts again.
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
            | CaptureProcess::Failed => Self::Release,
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
    /// follows. The cut is held before the call thread hears of it, so a thread busy with a
    /// close still runs it there, and one that ends first leaves it to the next launch. The
    /// earliest Stop held for the folder wins.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture (use
    /// [`cut_ended_capture`](Self::cut_ended_capture) with its folder), `Segments` when the cut
    /// cannot be held, or `NoAnswer` when the thread did not answer: the cut stays held.
    pub fn cut(&self, call_key: &CallKey, at: Timestamp) -> Result<(), CaptureError> {
        let folder = self
            .calls()
            .get(call_key)
            .map(|call| call.folder.clone())
            .ok_or(CaptureError::NotCapturing)?;
        self.shared.segments.hold_cut(&folder, at)?;
        self.ask(call_key, Request::RunHeldCut, ANSWER_MARGIN)
    }

    /// The cut of a folder whose capture already ended: it runs now. A folder a job holds stays
    /// owed until the next launch.
    ///
    /// # Errors
    ///
    /// Returns `Segments` when the cut cannot be held.
    pub fn cut_ended_capture(&self, folder: &Path, at: Timestamp) -> Result<(), CaptureError> {
        let owed = self.shared.segments.hold_cut(folder, at)?;
        run_cut(&self.shared.segments, folder, owed, CutHold::Release);
        Ok(())
    }
}

impl CallRun {
    /// Runs the cut the folder owes, if any. The helper is gone.
    pub(crate) fn run_held_cut(&self, hold: CutHold) {
        match self.shared.segments.held_cut(&self.folder) {
            Ok(Some(at)) => run_cut(&self.shared.segments, &self.folder, at, hold),
            Ok(None) => {}
            Err(error) => log_cut_failed(&error.to_string()),
        }
    }
}

/// Ends the stems of `folder` at `at`, then forgets the cut when `hold` lets it. A cut that
/// fails, or finds the folder busy, stays owed for the next close or the next launch.
pub(crate) fn run_cut(segments: &SegmentStore, folder: &Path, at: Timestamp, hold: CutHold) {
    match stem_writer::cut_folder_after(folder, at) {
        Ok(stem_writer::FolderCut::Busy) => {
            tracing::warn!("a Stop's cut found the call folder busy; it stays owed");
            return;
        }
        Ok(stem_writer::FolderCut::Clean | stem_writer::FolderCut::Cut { .. }) => {}
        Err(error) => {
            log_cut_failed(&error.to_string());
            return;
        }
    }
    match hold {
        CutHold::Keep => {}
        CutHold::Release => {
            if let Err(error) = segments.release_cut(folder, at) {
                log_cut_failed(&error.to_string());
            }
        }
    }
}

fn log_cut_failed(message: &str) {
    tracing::warn!(exception.message = %message, "a Stop's cut did not run; it stays owed");
}
