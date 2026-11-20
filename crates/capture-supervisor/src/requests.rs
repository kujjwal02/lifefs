//! What a pause, a resume and a stop do to the call's capture.

use jiff::Timestamp;
use lifefs_core::CallAudioLine;

use crate::closing::HelperClose;
use crate::lifecycle::{CaptureEvent, CaptureProcess};
use crate::run::{CallRun, Request, StartedLine};
use crate::{CaptureError, CaptureReport};

impl CallRun {
    pub(crate) fn take_request(&mut self, request: Request) -> Result<(), CaptureError> {
        match request {
            Request::Pause => {
                let outcome = self.pause();
                // Every outcome leaves no helper: the states that refuse a pause have none.
                self.helper_slot.lift_bar();
                outcome
            }
            Request::Resume => {
                self.apply(CaptureEvent::ResumeRequested)?;
                self.start_helper();
                Ok(())
            }
            Request::Stop => {
                self.apply(CaptureEvent::StopRequested)?;
                // The close can take `STOP_LIMIT`; the capture ended when the stop came.
                let ended_at = Timestamp::now();
                self.drop_helper(HelperClose::Stop);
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
        self.apply(CaptureEvent::PauseRequested)?;
        match self.state {
            CaptureProcess::Pausing => {
                self.drop_helper(HelperClose::Pause);
                self.apply(CaptureEvent::HelperClosed)
            }
            CaptureProcess::Idle
            | CaptureProcess::Spawning
            | CaptureProcess::Recording
            | CaptureProcess::Asleep { .. }
            | CaptureProcess::Paused
            | CaptureProcess::Stopping
            | CaptureProcess::Restarting { .. }
            | CaptureProcess::Failed => Ok(()),
        }
    }

    /// Writes `capture_ended`. A refused line stays owed in the segments database, and the next
    /// `Supervisor::new` writes it with the same time.
    fn write_end_line(&self, ended_at: Timestamp) {
        let segments = &self.shared.segments;
        let at = match segments.note_capture_ended(&self.folder, ended_at) {
            Ok(owed_at) => owed_at.unwrap_or(ended_at),
            Err(error) => {
                log_end_line_unrecorded(&error);
                ended_at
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
