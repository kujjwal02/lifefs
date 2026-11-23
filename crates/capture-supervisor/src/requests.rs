//! What a pause, a resume, a stop and a Stop's cut do to the call's capture.

use jiff::Timestamp;
use lifefs_core::CallAudioLine;

use crate::closing::HelperClose;
use crate::lifecycle::{CaptureEvent, CaptureProcess};
use crate::run::{CallRun, Request, StartedLine};
use crate::stop_cut::CutHold;
use crate::{CaptureError, CaptureReport};

impl CallRun {
    pub(crate) fn take_request(&mut self, request: Request) -> Result<(), CaptureError> {
        match request {
            Request::Pause { pause } => {
                let outcome = self.pause();
                // Every outcome leaves no helper: the states that refuse a pause have none.
                self.helper_slot.note_pause_handled(pause);
                outcome
            }
            Request::Resume => {
                self.apply(CaptureEvent::ResumeRequested)?;
                // A Stop's cut still open would end the resumed segments too.
                self.run_held_cut(CutHold::Close);
                self.start_helper();
                Ok(())
            }
            Request::RunHeldCut => {
                if self.helper.is_none() {
                    self.run_held_cut(CutHold::in_state(self.state));
                }
                Ok(())
            }
            Request::Stop => {
                let stop = self.state.helper_stop();
                self.apply(CaptureEvent::StopRequested)?;
                // The close can take `STOP_LIMIT`; the capture ended when the stop came.
                let ended_at = Timestamp::now();
                self.drop_helper(HelperClose::Stop(stop));
                let report = match self.started_line {
                    StartedLine::Written => {
                        self.write_end_line(ended_at);
                        CaptureReport::Stopped {
                            call_key: self.call_key.clone(),
                            folder: self.folder.clone(),
                        }
                    }
                    StartedLine::Owed => CaptureReport::StoppedEmpty {
                        call_key: self.call_key.clone(),
                    },
                };
                self.apply(CaptureEvent::HelperClosed)?;
                self.report(report);
                Ok(())
            }
        }
    }

    /// `PauseRequested` moves to `Pausing`, or leaves a paused call `Paused` with nothing to do.
    /// `Paused` follows the close, so it always means the helpers are gone.
    fn pause(&mut self) -> Result<(), CaptureError> {
        let stop = self.state.helper_stop();
        self.apply(CaptureEvent::PauseRequested)?;
        match self.state {
            CaptureProcess::Pausing => {
                self.drop_helper(HelperClose::Pause(stop));
                self.apply(CaptureEvent::HelperClosed)
            }
            CaptureProcess::Idle
            | CaptureProcess::Spawning { .. }
            | CaptureProcess::Recording
            | CaptureProcess::Asleep { .. }
            | CaptureProcess::Paused
            | CaptureProcess::Stopping
            | CaptureProcess::Restarting { .. }
            | CaptureProcess::Failed => Ok(()),
        }
    }

    /// Writes `capture_ended`. A refused line stays owed in the segments database, and the next
    /// `Supervisor::new` writes it with the same time. When the owed state was not recorded, the
    /// row still reads running, so only that recovery writes the line: two writes would carry two
    /// times and so two ids.
    fn write_end_line(&self, ended_at: Timestamp) {
        let segments = &self.shared.segments;
        let at = match segments.note_capture_ended(&self.folder, ended_at) {
            Ok(owed_at) => owed_at.unwrap_or(ended_at),
            Err(error) => {
                log_end_line_unrecorded(&error);
                return;
            }
        };
        let line = CallAudioLine::CaptureEnded {
            call_key: self.call_key.clone(),
            at,
        };
        if self.write_line(&line).is_ok()
            && let Err(error) = segments.note_end_line_stored(&self.folder)
        {
            log_end_line_unrecorded(&error);
        }
    }
}

fn log_end_line_unrecorded(error: &rusqlite::Error) {
    tracing::warn!(exception.message = %error, "the end line state was not recorded");
}
