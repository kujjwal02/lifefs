//! The Mac's part of a user Stop (decision 104): the capture of each stopped session ends its
//! stem files at the Stop, so no audio recorded after it reaches speech to text, the mix,
//! diarization or the archive. The supervisor runs the cut where the segment closes.

use std::path::PathBuf;
use std::sync::PoisonError;

use jiff::Timestamp;
use lifefs_capture_supervisor::{
    CaptureError, call_key_of_folder, call_start_of_folder, cut_ended_capture,
};
use lifefs_core::{CallKey, SourceKind};

use super::{CaptureDriver, Driven};

impl CaptureDriver {
    /// Cuts the capture of each of `session_ids`, of `source`, at `at` by the Mac's clock. A
    /// session the driver does not follow, or of a source this Mac does not capture, has no
    /// capture to cut. Blocks for up to a few seconds per capture: call it off the async
    /// runtime.
    pub fn cut_at_stop(&self, source: SourceKind, session_ids: &[String], at: Timestamp) {
        for call_key in self.call_keys_of(source, session_ids) {
            self.cut_call(&call_key, at);
        }
    }

    /// Cuts the capture of `call_key` at `at`. A capture that already ended is cut in its
    /// folder: the one of the key that started last before the Stop.
    pub(super) fn cut_call(&self, call_key: &CallKey, at: Timestamp) {
        match self.supervisor.cut(call_key, at) {
            Ok(()) => {}
            Err(CaptureError::NoAnswer) => tracing::warn!(
                "the capture thread did not answer a Stop's cut; its next close or repair runs it"
            ),
            Err(CaptureError::NotCapturing) => {
                let Some(folder) = self.folder_live_at(call_key, at) else {
                    return;
                };
                if let Err(error) = cut_ended_capture(&folder, at) {
                    log_cut_refused(&error);
                }
            }
            Err(
                error @ (CaptureError::InvalidTransition { .. }
                | CaptureError::AlreadyCapturing
                | CaptureError::HelperMissing(_)
                | CaptureError::CreateFolder { .. }
                | CaptureError::SpawnThread(_)
                | CaptureError::Segments(_)
                | CaptureError::HoldCut(_)),
            ) => log_cut_refused(&error),
        }
    }

    /// The call key of each session's capture.
    fn call_keys_of(&self, source: SourceKind, session_ids: &[String]) -> Vec<CallKey> {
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
    }

    /// The folder of `call_key`'s capture that started last before `at`, which recorded at
    /// the Stop. A folder that started after it is a later capture's.
    fn folder_live_at(&self, call_key: &CallKey, at: Timestamp) -> Option<PathBuf> {
        let Ok(folders) = std::fs::read_dir(&self.call_media) else {
            crate::log::warn(
                "capture.call_media_unread",
                "could not list the call folders, so a Stop's cut may not reach its folder",
            );
            return None;
        };
        folders
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_str()?;
                let started_at = call_start_of_folder(name)?;
                let is_key = call_key_of_folder(name).as_ref() == Some(call_key);
                (is_key && started_at <= at).then(|| (started_at, entry.path()))
            })
            .max_by_key(|(started_at, _)| *started_at)
            .map(|(_, folder)| folder)
    }
}

fn log_cut_refused(error: &CaptureError) {
    tracing::error!(
        exception.message = %error,
        "the capture did not take a Stop's cut; audio after the Stop may stay in its folder"
    );
}
