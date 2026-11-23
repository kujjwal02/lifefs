//! The Mac's part of a user Stop (decision 101): the capture of each stopped session ends its
//! stem files at the Stop, so no audio recorded after it reaches speech to text, the mix,
//! diarization or the archive, and its video segments end at the last fragment before it. The
//! supervisor runs the cut where the segment closes. A Stop or a resume the call folder does not
//! take is kept in the job queue, and the call's job moves it into the folder before any read.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use jiff::Timestamp;
use lifefs_capture_supervisor::{StopCutError, call_key_of_folder, call_start_of_folder};
use lifefs_core::{CallKey, SourceKind};
use lifefs_desktop_jobs::{DesktopJobError, StopMark};

use super::notices::CaptureNotice;
use super::{CaptureDriver, Driven};

impl CaptureDriver {
    /// Cuts the capture of each of `session_ids`, of `source`, at `at` by the Mac's clock. A
    /// session the driver does not follow, or of a source this Mac does not capture, has no
    /// capture to cut. It reads the call folders when a capture already ended: call it off the
    /// async runtime.
    pub fn cut_at_stop(&self, source: SourceKind, session_ids: &[String], at: Timestamp) {
        for call_key in self.call_keys_of(source, session_ids) {
            self.cut_call(&call_key, at);
        }
    }

    /// Cuts the capture of `call_key` at `at`. A capture that already ended is cut in its
    /// folder: the one of the key that started last before the Stop. Never waits for the
    /// capture's thread.
    pub(super) fn cut_call(&self, call_key: &CallKey, at: Timestamp) {
        let held = match self.supervisor.cut(call_key, at) {
            Err(StopCutError::NotCapturing) => match self.folder_live_at(call_key, at) {
                Some(folder) => self.cut_ended_capture(call_key, &folder, at),
                None => Ok(()),
            },
            held @ (Ok(()) | Err(StopCutError::Hold { .. })) => held,
        };
        match held {
            Ok(()) | Err(StopCutError::NotCapturing) => {}
            Err(StopCutError::Hold { folder, source }) => {
                log_hold_failed(&self.call_log_key.log_id(call_key.as_str()), &source);
                self.keep_stop_mark(call_key, &folder, StopMark::Stop, at);
            }
        }
    }

    /// Cuts a folder whose capture ended. A folder whose resume the job queue keeps gets the
    /// Stop there too: a cut now would end the media recorded after that resume.
    fn cut_ended_capture(
        &self,
        call_key: &CallKey,
        folder: &Path,
        at: Timestamp,
    ) -> Result<(), StopCutError> {
        match self.job_queue.has_stop_marks(folder) {
            Ok(true) => {
                self.keep_stop_mark(call_key, folder, StopMark::Stop, at);
                Ok(())
            }
            // A queue that does not read cannot keep the Stop either; a cut now leaks nothing.
            Ok(false) | Err(_) => self.supervisor.cut_ended_capture(call_key, folder, at),
        }
    }

    /// Keeps a Stop or a resume the call folder did not take in the job queue, where the call's
    /// job moves it into the folder before any step reads it. A resume is told to the owner
    /// either way; a Stop only when the queue refuses it too, as the job alerts on its own.
    pub(super) fn keep_stop_mark(
        &self,
        call_key: &CallKey,
        folder: &Path,
        mark: StopMark,
        at: Timestamp,
    ) {
        let kept = self.job_queue.keep_stop_mark(folder, mark, at);
        if let Err(error) = &kept {
            log_mark_not_kept(&self.call_log_key.log_id(call_key.as_str()), error);
        }
        let notice = match (mark, kept.is_ok()) {
            (StopMark::Stop, true) => return,
            (StopMark::Stop, false) => CaptureNotice::StopNotKept,
            (StopMark::Resume, true) => CaptureNotice::ResumeNotNoted,
            (StopMark::Resume, false) => CaptureNotice::ResumeNotKept,
        };
        self.notify(call_key, notice);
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

fn log_hold_failed(log_id: &str, error: &dyn std::error::Error) {
    tracing::error!(
        call.id = %log_id,
        exception.message = %error,
        "a Stop was not held in the call folder; the job queue keeps it for the call's job"
    );
}

fn log_mark_not_kept(log_id: &str, error: &DesktopJobError) {
    tracing::error!(
        call.id = %log_id,
        error.kind = error.kind(),
        "a Stop or resume the call folder did not take was not kept in the job queue either"
    );
}
