//! What each report of the capture supervisor does: a stopped call's folder gets its job, and a
//! failed call is refused.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use lifefs_capture_supervisor::CaptureReport;
use lifefs_core::CallKey;
use tokio::sync::broadcast::error::RecvError;

use super::call_audio::CallAudio;
use super::{CaptureDriver, Driven};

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
            Err(RecvError::Lagged(_)) => crate::log::error(
                "capture.reports_lagged",
                "capture reports were dropped; a stopped call may lack its transcription job",
            ),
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
            CaptureReport::Failed { call_key } => self.refuse_failed_call(&call_key),
            CaptureReport::BothStemsSilent { .. } => crate::log::warn(
                "capture.both_stems_silent",
                "both stems of a call are silent",
            ),
        }
    }

    /// Queues the folder's job when the stop ended the call.
    fn enqueue_ended_call(&self, call_key: CallKey, folder: PathBuf) {
        // The reconcile holds this lock for a whole pass and forgets a call it stops,
        // so a call still recording or held here was paused, not ended: its folder is
        // not done. A refused call never records again, so its folder is done.
        let audio = match &*self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
            Driven::Driving { calls, .. } => {
                calls.get(&call_key).copied().unwrap_or(CallAudio::Absent)
            }
            // The quit stopped every call, so every folder is done.
            Driven::Closed => CallAudio::Absent,
        };
        match audio {
            CallAudio::Recording | CallAudio::Held => return,
            CallAudio::Absent | CallAudio::Refused => {}
        }
        self.enqueue(call_key, folder);
    }

    /// Marks the call refused, then stops its capture.
    fn refuse_failed_call(&self, call_key: &CallKey) {
        crate::log::error(
            "capture.failed",
            "call audio capture failed after its restarts; the call has captions only",
        );
        match &mut *self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
            Driven::Driving { calls, .. } => {
                calls.insert(call_key.clone(), CallAudio::Refused);
            }
            Driven::Closed => {}
        }
        // Frees the call key in the supervisor. The lock is not held: a stop can
        // take 12 s, and a pause of another call must not wait for it.
        if self.supervisor.stop(call_key).is_err() {
            crate::log::warn(
                "capture.stop_after_failure_failed",
                "could not stop a failed call's capture",
            );
        }
    }
}

fn log_capture_started() {
    tracing::info!("call audio capture started");
}

fn log_capture_ended_empty() {
    tracing::info!("call audio capture ended with no audio to transcribe");
}
