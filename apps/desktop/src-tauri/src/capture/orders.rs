//! Sends one order to the supervisor and reads its refusal into the call's next state.

use jiff::Timestamp;
use lifefs_capture_supervisor::CaptureError;
use lifefs_core::CallKey;

use super::call_audio::{CallAudio, CaptureOrder};
use super::{CaptureDriver, DrivenCalls};

impl CaptureDriver {
    /// Sends one order, logs the call moment it marks, and returns the state the call is in
    /// after it. This is the only place that calls `Supervisor::pause`.
    pub(super) fn send(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        order: CaptureOrder,
        current: CallAudio,
        wanted: CallAudio,
        now: Timestamp,
    ) -> CallAudio {
        let opening = self.opening_of(call_key, current, order);
        let next = self.send_order(driving, call_key, order, current, wanted, now);
        self.log_moment(call_key, (current, order, next), opening);
        next
    }

    fn send_order(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        order: CaptureOrder,
        current: CallAudio,
        wanted: CallAudio,
        now: Timestamp,
    ) -> CallAudio {
        let sent = match order {
            CaptureOrder::Start => self.supervisor.start(call_key.clone()).map(|folder| {
                driving.folders.insert(call_key.clone(), folder);
            }),
            CaptureOrder::Pause => self.supervisor.pause(call_key),
            CaptureOrder::Resume => self.supervisor.resume(call_key),
            CaptureOrder::Stop => self.supervisor.stop(call_key),
        };
        let Err(error) = sent else {
            return wanted;
        };
        tracing::error!(
            exception.message = %error,
            capture.order = order_name(order),
            "the capture supervisor refused an order"
        );
        match order {
            CaptureOrder::Start => current.start_refused(now),
            CaptureOrder::Resume => match error {
                // The call's thread is gone, so its folder is done and a later start makes a
                // new one.
                CaptureError::NotCapturing => {
                    self.enqueue_released_folder(driving, call_key);
                    current.start_refused(now)
                }
                CaptureError::InvalidTransition { .. }
                | CaptureError::AlreadyCapturing
                | CaptureError::HelperMissing(_)
                | CaptureError::CreateFolder { .. }
                | CaptureError::SpawnThread(_)
                | CaptureError::NoAnswer
                | CaptureError::Segments(_) => current.resume_refused(now),
            },
            CaptureOrder::Pause => self.pause_refused(call_key, &error, current, wanted, now),
            // The supervisor holds no capture for the call after these two, so the call is
            // forgotten. After any other error it may still hold one: the call stays as it was
            // and the next reconcile sends the stop again.
            CaptureOrder::Stop => match error {
                CaptureError::NotCapturing => {
                    self.enqueue_released_folder(driving, call_key);
                    wanted
                }
                CaptureError::NoAnswer => wanted,
                CaptureError::InvalidTransition { .. }
                | CaptureError::AlreadyCapturing
                | CaptureError::HelperMissing(_)
                | CaptureError::CreateFolder { .. }
                | CaptureError::SpawnThread(_)
                | CaptureError::Segments(_) => current,
            },
        }
    }

    /// A pause that fails must still stop the samples.
    fn pause_refused(
        &self,
        call_key: &CallKey,
        error: &CaptureError,
        current: CallAudio,
        wanted: CallAudio,
        now: Timestamp,
    ) -> CallAudio {
        // The supervisor killed the helper itself and counts the call as paused, so the capture
        // and its folder go on at the next resume.
        if matches!(error, CaptureError::NoAnswer) {
            return wanted;
        }
        if self.supervisor.stop(call_key).is_ok() {
            // The stop's report queues the folder's job; a later start makes a new folder.
            return current.start_refused(now);
        }
        // A stop that fails too leaves the call as it was, so the next reconcile sends the
        // pause again.
        crate::log::error(
            "capture.pause_and_stop_failed",
            "a paused call's audio could not be paused or stopped; trying again",
        );
        current
    }

    /// Queues the job of a folder whose capture the supervisor no longer holds, when no report
    /// will: its thread ended without one reaching this driver.
    fn enqueue_released_folder(&self, driving: &DrivenCalls, call_key: &CallKey) {
        if let Some(folder) = driving.folders.get(call_key) {
            self.enqueue_if_audio(call_key.clone(), folder.clone());
        }
    }
}

const fn order_name(order: CaptureOrder) -> &'static str {
    match order {
        CaptureOrder::Start => "start",
        CaptureOrder::Pause => "pause",
        CaptureOrder::Resume => "resume",
        CaptureOrder::Stop => "stop",
    }
}
