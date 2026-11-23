//! The Mac's part of a user Stop (decision 101): the capture of each stopped session ends its
//! stem files at the Stop, so no audio recorded after it reaches speech to text, the mix,
//! diarization or the archive. The supervisor runs the cut where the segment closes.

use std::path::PathBuf;
use std::sync::PoisonError;

use jiff::Timestamp;
use lifefs_capture_supervisor::CaptureError;
use lifefs_core::{CallKey, SourceKind};

use super::{CaptureDriver, Driven};

impl CaptureDriver {
    /// Cuts the capture of each of `session_ids`, of `source`, at `at` by the Mac's clock. A
    /// session the driver does not follow, or of a source this Mac does not capture, has no
    /// capture to cut. Blocks for up to a few seconds per capture: call it off the async
    /// runtime.
    pub fn cut_at_stop(&self, source: SourceKind, session_ids: &[String], at: Timestamp) {
        for (call_key, folder) in self.captures_of(source, session_ids) {
            match self.supervisor.cut(&call_key, at) {
                Ok(()) => {}
                // The capture ended before the Stop reached it: its folder is cut as it stands.
                Err(CaptureError::NotCapturing) => {
                    let Some(folder) = folder else {
                        continue;
                    };
                    if let Err(error) = self.supervisor.cut_ended_capture(&folder, at) {
                        log_cut_refused(&error);
                    }
                }
                Err(error) => log_cut_refused(&error),
            }
        }
    }

    /// The call key and, while the supervisor holds it, the folder of each session's capture.
    fn captures_of(
        &self,
        source: SourceKind,
        session_ids: &[String],
    ) -> Vec<(CallKey, Option<PathBuf>)> {
        let driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let driving = match &*driven {
            Driven::Driving(driving) => driving,
            Driven::Closing | Driven::Closed => return Vec::new(),
        };
        let mut call_keys: Vec<CallKey> = session_ids
            .iter()
            .filter_map(|session_id| match source {
                SourceKind::Meet => driving.meet.call_key_of(session_id).cloned(),
                // A huddle's session id is its call key.
                SourceKind::SlackHuddle => CallKey::parse(session_id).ok(),
                SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
            })
            .collect();
        call_keys.sort();
        call_keys.dedup();
        call_keys
            .into_iter()
            .map(|call_key| {
                let folder = driving.folders.get(&call_key).cloned();
                (call_key, folder)
            })
            .collect()
    }
}

fn log_cut_refused(error: &CaptureError) {
    tracing::error!(
        exception.message = %error,
        "the capture did not take a Stop's cut; audio after the Stop may stay in its folder"
    );
}
