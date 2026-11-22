//! Names the huddle's window to the supervisor, which starts window video beside an open audio
//! segment. Each reason the video does not start is logged once, when it begins to hold.

use lifefs_capture_supervisor::WindowHint;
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

impl CaptureDriver {
    /// Sends the huddle's window hint when it differs from the one the capture holds, and logs
    /// a new reason when it cannot. The first huddle that records asks for Screen Recording.
    pub(super) fn start_huddle_video(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        state: CallAudio,
    ) {
        let sent = self
            .huddle_window_hint(call_key, state)
            .and_then(|window_hint| self.send_window_hint(driving, call_key, window_hint));
        match sent {
            Ok(()) => driving.video_skip = None,
            Err(skip) => {
                let skipped = Some((call_key.clone(), skip));
                if driving.video_skip != skipped {
                    tracing::info!(
                        call.id = self.call_log_key.log_id(call_key.as_str()),
                        video.skip_reason = skip.name(),
                        "the huddle video did not start"
                    );
                    driving.video_skip = skipped;
                }
            }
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
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::ResumeDue { .. }
            | CallAudio::GaveUp => return Err(VideoSkip::AudioNotRecording),
        }
        let log_id = || self.call_log_key.log_id(call_key.as_str());
        if !video_permission::allows_video(&self.app, &self.video_permission, log_id) {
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

    /// Sends `window_hint` unless the capture holds it already. A refusal warns once while it
    /// repeats, as a skip reason is logged once.
    fn send_window_hint(
        &self,
        driving: &mut DrivenCalls,
        call_key: &CallKey,
        window_hint: WindowHint,
    ) -> Result<(), VideoSkip> {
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
            Err(error) => {
                let is_repeat =
                    driving.video_skip == Some((call_key.clone(), VideoSkip::WindowRefused));
                if !is_repeat {
                    tracing::warn!(exception.message = %error, "the huddle window did not reach video");
                }
                Err(VideoSkip::WindowRefused)
            }
        }
    }
}
