//! What each report of the capture supervisor does: a stopped call's folder gets its job, and a
//! problem the user can act on, or its end, becomes a notification.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use lifefs_capture_supervisor::{CallAudioState, CaptureReport, StopMark};
use lifefs_core::{CallKey, SourceKind};
use tokio::sync::broadcast::error::RecvError;

use super::call_audio::CallAudio;
use super::notices::{self, CaptureNotice};
use super::{CaptureDriver, Driven};

impl CaptureDriver {
    /// Where the audio of the server call holding `session_ids`, of `source`, is now, for the
    /// menu's audio row. `None` when this Mac captures none of them. A call's sessions share
    /// one capture, so the first key with a state answers.
    pub fn call_audio_state(
        &self,
        source: SourceKind,
        session_ids: &[String],
    ) -> Option<CallAudioState> {
        self.call_keys_of(source, session_ids)
            .iter()
            .find_map(|call_key| self.supervisor.audio_state(call_key))
    }

    /// The detector feed's traces of the server call holding `session_ids`, of `source`: one
    /// for each call key this Mac captures. Capture lines name a call by the keyed hash of its
    /// call key, and the trace id derives from that `call.id`.
    pub fn call_traces(
        &self,
        source: SourceKind,
        session_ids: &[String],
    ) -> Vec<lifefs_detectors::TraceKey> {
        self.call_keys_of(source, session_ids)
            .iter()
            .map(|call_key| {
                let log_id = self.call_log_key.log_id(call_key.as_str());
                let trace = telemetry::trace::TraceId::for_call(&log_id);
                lifefs_detectors::TraceKey::new(&trace.to_string())
            })
            .collect()
    }
}

impl CaptureDriver {
    /// Asks the capture helpers of the call whose log id is `log_id` to dump their flight
    /// recorders, at a call problem the detectors found.
    pub fn request_recorder_dumps(&self, log_id: &str) {
        self.supervisor.request_recorder_dumps(log_id);
    }
}

pub(super) async fn follow_reports(
    driver: Arc<CaptureDriver>,
    mut reports: tokio::sync::broadcast::Receiver<CaptureReport>,
) {
    loop {
        match reports.recv().await {
            Ok(report) => {
                let taker = Arc::clone(&driver);
                // The queue write is file I/O.
                if tauri::async_runtime::spawn_blocking(move || taker.take_report(report))
                    .await
                    .is_err()
                {
                    crate::log::error("capture.report_panicked", "a capture report panicked");
                }
            }
            Err(RecvError::Lagged(_)) => {
                crate::log::error(
                    "capture.reports_lagged",
                    "capture reports were dropped; queueing every stopped call folder",
                );
                // A dropped `Stopped` report left its folder with no job. Every folder no
                // capture holds is done, and the queue ignores a folder it already has.
                // A dropped `MarksNotKept` report left its notices with the supervisor.
                let repair = Arc::clone(&driver);
                if tauri::async_runtime::spawn_blocking(move || {
                    repair.notify_unkept_marks();
                    repair.enqueue_released_folders();
                })
                .await
                .is_err()
                {
                    crate::log::error(
                        "capture.folder_scan_panicked",
                        "the call folder scan panicked",
                    );
                }
            }
            Err(RecvError::Closed) => return,
        }
    }
}

impl CaptureDriver {
    fn take_report(&self, report: CaptureReport) {
        match report {
            CaptureReport::Started { .. } => log_capture_started(),
            CaptureReport::Stopped { call_key, folder } => {
                self.enqueue_ended_call(call_key, folder);
            }
            CaptureReport::StoppedEmpty { .. } => log_capture_ended_empty(),
            CaptureReport::AudioDown { call_key, .. } => {
                self.notify(&call_key, CaptureNotice::AudioDown);
            }
            CaptureReport::AudioBack { call_key } => {
                self.notify(&call_key, CaptureNotice::AudioBack);
            }
            CaptureReport::BothStemsSilent { call_key } => {
                self.notify(&call_key, CaptureNotice::BothStemsSilent);
            }
            CaptureReport::SystemAudioSilent { call_key } => {
                self.notify(&call_key, CaptureNotice::SystemAudioSilent);
            }
            CaptureReport::MicMissing { call_key } => {
                self.notify(&call_key, CaptureNotice::MicMissing);
            }
            CaptureReport::SystemAudioMissing { call_key } => {
                self.notify(&call_key, CaptureNotice::SystemAudioMissing);
            }
            CaptureReport::PermissionMissing { call_key, service } => {
                self.notify(&call_key, CaptureNotice::PermissionMissing(service));
            }
            CaptureReport::MicUnavailable { call_key } => {
                self.notify(&call_key, CaptureNotice::MicUnavailable);
            }
            CaptureReport::VideoFailed { call_key } => {
                self.notify(&call_key, CaptureNotice::VideoFailed);
            }
            CaptureReport::MarkKeptForJob { call_key, mark } => match mark {
                // The call job tells the owner if it cannot move the Stop either.
                StopMark::Stop => {}
                StopMark::Resume => self.notify(&call_key, CaptureNotice::ResumeNotNoted),
            },
            CaptureReport::MarksNotKept => self.notify_unkept_marks(),
        }
    }

    /// Tells the owner of each Stop and resume neither its folder nor the job queue took.
    pub(super) fn notify_unkept_marks(&self) {
        for (call_key, mark) in self.supervisor.take_unkept_marks() {
            let notice = match mark {
                StopMark::Stop => CaptureNotice::StopNotKept,
                StopMark::Resume => CaptureNotice::ResumeNotKept,
            };
            self.notify(&call_key, notice);
        }
    }

    fn notify(&self, call_key: &CallKey, notice: CaptureNotice) {
        notices::notify(
            &self.app,
            notice,
            &self.call_log_key.log_id(call_key.as_str()),
        );
    }

    fn enqueue_ended_call(&self, call_key: CallKey, folder: PathBuf) {
        // The reconcile holds this lock for a whole pass and forgets a call it stops,
        // so a call that still holds a capture here was paused, not ended: its folder is
        // not done. Any other state holds no capture, so its folder is done.
        let audio = match &*self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
            Driven::Driving(driving) => driving
                .calls
                .get(&call_key)
                .copied()
                .unwrap_or(CallAudio::Absent),
            // The quit stops every call, so every folder is done.
            Driven::Closing | Driven::Closed => CallAudio::Absent,
        };
        if audio.holds_capture() {
            return;
        }
        self.enqueue(call_key, folder);
    }
}

fn log_capture_started() {
    tracing::info!("call audio capture started");
}

fn log_capture_ended_empty() {
    tracing::info!("call audio capture ended with no audio to transcribe");
}
