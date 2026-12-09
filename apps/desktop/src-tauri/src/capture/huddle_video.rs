//! Names the huddle's window to the supervisor, which starts window video beside an open audio
//! segment. Each reason the video does not start is logged once, when it begins to hold.

use lifefs_capture_supervisor::{CaptureError, WindowHint};
use lifefs_core::CallKey;

use super::call_audio::CallAudio;
use super::video_permission;
use super::{CaptureDriver, DrivenCalls, SLACK_BUNDLE_ID};
use crate::huddle::HuddleWindowSeen;

/// Why the huddle video does not start on this reconcile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VideoSkip {
    /// Video records beside an open audio segment only. The call audio lines say why.
    AudioNotRecording,
    /// Screen Recording is being read, or is denied. The video permission lines say which.
    ScreenRecordingNotGranted,
    /// The reader has not seen the huddle content in a window with a window id.
    WindowUnseen,
    /// The window the reader saw belongs to an earlier huddle, so it shows another conversation.
    WindowOfOtherHuddle,
    /// The supervisor refused the window. Each reconcile sends it again.
    WindowRefused,
}

impl VideoSkip {
    const fn name(self) -> &'static str {
        match self {
            Self::AudioNotRecording => "audio_not_recording",
            Self::ScreenRecordingNotGranted => "screen_recording_not_granted",
            Self::WindowUnseen => "window_unseen",
            Self::WindowOfOtherHuddle => "window_of_other_huddle",
            Self::WindowRefused => "window_refused",
        }
    }
}

/// Why this reconcile sent no window hint.
enum NotSent {
    Skipped(VideoSkip),
    /// The supervisor refused the hint, for the error's reason.
    Refused(CaptureError),
}

impl NotSent {
    const fn skip(&self) -> VideoSkip {
        match self {
            Self::Skipped(skip) => *skip,
            Self::Refused(_) => VideoSkip::WindowRefused,
        }
    }
}

impl CaptureDriver {
    /// Sends the huddle's window hint when it differs from the one the capture holds, and logs
    /// a new reason when it cannot. The first huddle that records asks for Screen Recording.
    pub(super) fn start_huddle_video(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        state: CallAudio,
    ) {
        let sent = match self.huddle_window_hint(call_key, state) {
            Ok(window_hint) => self.send_window_hint(driving, call_key, window_hint),
            Err(skip) => Err(NotSent::Skipped(skip)),
        };
        let not_sent = match sent {
            Ok(()) => {
                driving.video_skip = None;
                return;
            }
            Err(not_sent) => not_sent,
        };
        let skipped = Some((call_key.clone(), not_sent.skip()));
        if driving.video_skip != skipped {
            self.log_not_sent(call_key, not_sent);
            driving.video_skip = skipped;
        }
    }

    fn log_not_sent(&self, call_key: &CallKey, not_sent: NotSent) {
        let call_id = self.call_log_key.log_id(call_key.as_str());
        match not_sent {
            NotSent::Skipped(skip) => log_skip(&call_id, skip),
            NotSent::Refused(error) => log_refusal(&call_id, &error),
        }
    }

    fn huddle_window_hint(
        &self,
        call_key: &CallKey,
        state: CallAudio,
    ) -> Result<WindowHint, VideoSkip> {
        match state {
            CallAudio::Recording => {}
            CallAudio::Absent
            | CallAudio::HeldUnstarted
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. } => return Err(VideoSkip::AudioNotRecording),
        }
        let log_id = || self.call_log_key.log_id(call_key.as_str());
        if !video_permission::allows_video(self, log_id) {
            return Err(VideoSkip::ScreenRecordingNotGranted);
        }
        let HuddleWindowSeen::Seen { huddle_id, window } = self.huddle.window_seen() else {
            return Err(VideoSkip::WindowUnseen);
        };
        if huddle_id.as_str() != call_key.as_str() {
            return Err(VideoSkip::WindowOfOtherHuddle);
        }
        Ok(WindowHint {
            bundle_id: SLACK_BUNDLE_ID.to_owned(),
            title: Some(window.title),
            pid: Some(window.pid),
            window_id: window.window_id,
        })
    }

    /// Sends `window_hint` unless the capture holds it already. The caller logs a refusal once
    /// while it repeats, as it logs each skip reason.
    fn send_window_hint(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        window_hint: WindowHint,
    ) -> Result<(), NotSent> {
        if driving.windows.get(call_key) == Some(&window_hint) {
            return Ok(());
        }
        match self
            .supervisor
            .set_video_window(call_key, window_hint.clone())
        {
            Ok(()) => {
                driving.windows.insert(call_key.clone(), window_hint);
                Ok(())
            }
            Err(error) => Err(NotSent::Refused(error)),
        }
    }
}

fn log_skip(call_id: &str, skip: VideoSkip) {
    tracing::info!(
        call.id = call_id,
        video.skip_reason = skip.name(),
        "the huddle video did not start"
    );
}

fn log_refusal(call_id: &str, error: &CaptureError) {
    tracing::warn!(
        call.id = call_id,
        video.skip_reason = VideoSkip::WindowRefused.name(),
        exception.message = %error,
        "the huddle window did not reach video"
    );
}
