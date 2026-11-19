//! What a pause, a resume and a stop do to the call's capture.

use jiff::Timestamp;
use lifefs_core::CallAudioLine;

use crate::lifecycle::{CaptureEvent, CaptureProcess, step};
use crate::run::{CallRun, PAUSE_LIMIT, Request, STOP_LIMIT, StartedLine};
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
                self.drop_helper(STOP_LIMIT);
                let report = match self.started_line {
                    StartedLine::Written => {
                        // A refused end line is in the log; the folder still has the audio.
                        self.write_line(&CallAudioLine::CaptureEnded {
                            call_key: self.call_key.clone(),
                            at: ended_at,
                        })
                        .ok();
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

    fn pause(&mut self) -> Result<(), CaptureError> {
        if self.state == CaptureProcess::Paused {
            return Ok(());
        }
        // Check the rule first, then close, then move: `Paused` means the helper is gone.
        step(&self.state, &CaptureEvent::HelperClosedForPause)?;
        self.drop_helper(PAUSE_LIMIT);
        self.apply(CaptureEvent::HelperClosedForPause)
    }
}
