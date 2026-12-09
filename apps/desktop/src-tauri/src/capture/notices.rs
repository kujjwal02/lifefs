//! The notification for each capture report the user can act on. The supervisor sends each one
//! when its condition starts, so a notice never repeats while the condition lasts.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use lifefs_capture_supervisor::PermissionService;
use lifefs_core::SourceKind;

use super::CaptureDriver;
use crate::notifications::{self, NoteAlert};

/// What went wrong in a running capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CaptureNotice {
    BothStemsSilent,
    SystemAudioSilent,
    MicMissing,
    SystemAudioMissing,
    PermissionMissing(PermissionService),
    MicUnavailable,
    VideoFailed,
    /// The quick restarts did not bring the call's audio back. Restarts go on.
    AudioDown,
    /// The call's audio has recorded steadily again after an `AudioDown`.
    AudioBack,
    /// The call window records again after a video outage the user was told of.
    VideoBack,
    /// A resume is not in the call folder, and the job queue keeps it for the call's job.
    ResumeNotNoted,
    /// A resume is neither in the call folder nor in the job queue.
    ResumeNotKept,
    /// A user Stop is neither in the call folder nor in the job queue.
    StopNotKept,
}

impl CaptureNotice {
    /// The code of the line logged with the notice: its `error.kind` for a problem, its
    /// `notice.kind` for a recovery. The audio outage codes are the supervisor's event names, so
    /// one outage has one spelling in the log.
    const fn kind(self) -> &'static str {
        match self {
            Self::BothStemsSilent => "capture.both_stems_silent",
            Self::SystemAudioSilent => "capture.system_audio_silent",
            Self::MicMissing => "capture.mic_missing",
            Self::SystemAudioMissing => "capture.system_audio_missing",
            Self::PermissionMissing(_) => "capture.permission_missing",
            Self::MicUnavailable => "capture.mic_unavailable",
            Self::VideoFailed => "capture.video_failed",
            Self::AudioDown => "capture.audio.down",
            Self::AudioBack => "capture.audio.back",
            Self::VideoBack => "capture.video.back",
            Self::ResumeNotNoted => "capture.resume_not_noted",
            Self::ResumeNotKept => "capture.resume_not_kept",
            Self::StopNotKept => "capture.stop_not_kept",
        }
    }

    /// A missing permission or a missing stem opens Settings on the Recording pane, where an
    /// unreadable permission shows; the rest open the menu bar menu, whose first row shows the
    /// live call.
    const fn click_target(self) -> &'static str {
        match self {
            Self::PermissionMissing(_) | Self::MicMissing | Self::SystemAudioMissing => {
                notifications::PERMISSIONS_ALERT_ID
            }
            Self::BothStemsSilent
            | Self::SystemAudioSilent
            | Self::MicUnavailable
            | Self::VideoFailed
            | Self::AudioDown
            | Self::AudioBack
            | Self::VideoBack
            | Self::ResumeNotNoted
            | Self::ResumeNotKept
            | Self::StopNotKept => notifications::CAPTURE_ALERT_ID,
        }
    }

    /// Whether the notice tells the user the call window does not record.
    const fn stops_video(self) -> bool {
        match self {
            Self::VideoFailed | Self::PermissionMissing(PermissionService::ScreenRecording) => true,
            Self::PermissionMissing(
                PermissionService::Microphone | PermissionService::AudioCapture,
            )
            | Self::BothStemsSilent
            | Self::SystemAudioSilent
            | Self::MicMissing
            | Self::SystemAudioMissing
            | Self::MicUnavailable
            | Self::AudioDown
            | Self::AudioBack
            | Self::VideoBack
            | Self::ResumeNotNoted
            | Self::ResumeNotKept
            | Self::StopNotKept => false,
        }
    }

    fn alert(self) -> NoteAlert {
        let (title, body) = match self {
            Self::BothStemsSilent => (
                "No sound in this call",
                "Neither your mic nor the call has made a sound for 5 minutes. Recording goes on.",
            ),
            Self::SystemAudioSilent => (
                "No sound from the other people",
                "The other people have made no sound for a minute. Check the call's output \
                 device. Recording goes on.",
            ),
            Self::MicMissing => (
                "Your mic is not recording",
                "lifefs has recorded nothing from your mic for a minute. Check Microphone access \
                 in System Settings, Privacy & Security, and the free disk space. The other \
                 people still record.",
            ),
            Self::SystemAudioMissing => (
                "The other people are not recording",
                "lifefs has recorded none of the other people for a minute. Check System Audio \
                 Recording access in System Settings, Privacy & Security, and the free disk \
                 space. Your mic still records.",
            ),
            Self::PermissionMissing(service) => permission_text(service),
            Self::MicUnavailable => (
                "No microphone",
                "lifefs found no microphone it can use, so your voice is not recorded. It tries \
                 again every 15 seconds.",
            ),
            Self::VideoFailed => (
                "Call video stopped",
                "lifefs could not keep recording the call video. Audio recording goes on.",
            ),
            Self::AudioDown => return audio_down_alert(self.click_target()),
            Self::AudioBack => ("Audio recording back", "lifefs records audio again."),
            Self::VideoBack => ("Call video back", "lifefs records the call video again."),
            Self::ResumeNotNoted => (
                "Resume not saved with the call",
                "Recording goes on, but lifefs could not save your Resume in the call folder. \
                 Free disk space: the call is transcribed once your Resume is saved.",
            ),
            Self::ResumeNotKept => (
                "Resume not saved",
                "Recording goes on, but lifefs could not save your Resume. If you chose Stop \
                 before it, lifefs will remove what is recorded after your Stop. Free disk \
                 space, then choose Stop recording and Resume recording in the lifefs menu.",
            ),
            Self::StopNotKept => (
                "Stop not saved",
                "lifefs could not save your Stop, so what was recorded after it stays in the \
                 call and may be transcribed and archived. Free disk space.",
            ),
        };
        NoteAlert {
            title: title.to_owned(),
            body: body.to_owned(),
            click_target: self.click_target().to_owned(),
        }
    }
}

/// The restart interval comes from the supervisor, so the text cannot drift from the restarts.
fn audio_down_alert(click_target: &str) -> NoteAlert {
    let retry_s = lifefs_capture_supervisor::AUDIO_LATE_DELAY.as_secs();
    NoteAlert {
        title: "Audio recording stopped".to_owned(),
        // No caption line: a call-audio-only call has no caption source.
        body: format!(
            "lifefs stopped recording audio and could not restart it. It tries again every \
             {retry_s} seconds and when a device connects."
        ),
        click_target: click_target.to_owned(),
    }
}

/// The notice for a macOS permission that reads Denied or Restricted.
fn permission_text(service: PermissionService) -> (&'static str, &'static str) {
    match service {
        PermissionService::Microphone => (
            "Microphone access is off",
            "lifefs cannot record your voice. Turn it on in System Settings, Privacy & \
             Security, Microphone.",
        ),
        PermissionService::AudioCapture => (
            "System Audio Recording access is off",
            "lifefs cannot record the other people. Turn it on in System Settings, Privacy & \
             Security, Screen & System Audio Recording.",
        ),
        PermissionService::ScreenRecording => (
            "Screen Recording access is off",
            "lifefs cannot record the call video. Turn it on in System Settings, Privacy & \
             Security, Screen & System Audio Recording. Audio recording goes on.",
        ),
    }
}

impl CaptureDriver {
    /// The call window of the call whose lines carry `log_id` records again. The detector feed
    /// tells it, since the supervisor reports only the video's failure. Only a call whose user
    /// read that its video stopped hears it is back (decision 136): a short outage the
    /// supervisor never told recovers silently.
    pub fn notify_video_back(&self, log_id: &str) {
        if self.told_video_outages.end(log_id) == VideoOutage::Told {
            self.notify_capture(CaptureNotice::VideoBack, log_id);
        }
    }

    /// The `call.id` the capture lines of each session's call carry, for a notice that names the
    /// server call. Empty for a session this Mac does not capture.
    pub fn call_log_ids(&self, source: SourceKind, session_ids: &[String]) -> Vec<String> {
        self.call_keys_of(source, session_ids)
            .iter()
            .map(|call_key| self.call_log_key.log_id(call_key.as_str()))
            .collect()
    }

    /// Logs the notice with the call's log id and submits its notification. `send` logs its own
    /// failure.
    pub(super) fn notify_capture(&self, notice: CaptureNotice, log_id: &str) {
        log_notice(notice, log_id);
        if notice.stops_video() {
            self.told_video_outages.tell(log_id);
        }
        if let CaptureNotice::PermissionMissing(service) = notice {
            if service == PermissionService::AudioCapture {
                crate::permission_rows::note_system_audio_refused(&self.app);
            }
            // The menu reads permissions on a slow timer; a refusal a call met shows at once.
            crate::tray::menu_reads::read_permissions_soon(&self.app);
        }
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            notifications::send(&app, notice.alert()).await.ok();
        });
    }
}

fn log_notice(notice: CaptureNotice, log_id: &str) {
    match notice {
        CaptureNotice::PermissionMissing(service) => {
            log_permission_missing(notice.kind(), service, log_id);
        }
        CaptureNotice::BothStemsSilent
        | CaptureNotice::SystemAudioSilent
        | CaptureNotice::MicMissing
        | CaptureNotice::SystemAudioMissing
        | CaptureNotice::MicUnavailable
        | CaptureNotice::VideoFailed
        | CaptureNotice::AudioDown
        | CaptureNotice::ResumeNotNoted
        | CaptureNotice::ResumeNotKept
        | CaptureNotice::StopNotKept => log_capture_problem(notice.kind(), log_id),
        CaptureNotice::AudioBack | CaptureNotice::VideoBack => {
            log_capture_recovered(notice.kind(), log_id);
        }
    }
}

// The log calls live apart because each `tracing` macro counts toward `log_notice`'s
// complexity limit.
fn log_permission_missing(kind: &str, service: PermissionService, log_id: &str) {
    tracing::warn!(
        error.kind = kind,
        call.id = log_id,
        permission.service = service.as_str(),
        "a capture permission is missing"
    );
}

fn log_capture_problem(kind: &str, log_id: &str) {
    tracing::warn!(
        error.kind = kind,
        call.id = log_id,
        "a capture problem reached the user"
    );
}

// The recovery's own event line comes from the supervisor; this line says the user was told.
fn log_capture_recovered(kind: &str, log_id: &str) {
    tracing::info!(
        notice.kind = kind,
        call.id = log_id,
        "a capture recovery reached the user"
    );
}

/// Whether the user of a call was told its video stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoOutage {
    Told,
    Untold,
}

/// Calls up to this many keep a told video outage, so one that ends without a return does not
/// grow the list for the app's whole run.
const KEPT_VIDEO_OUTAGES: usize = 64;

/// The `call.id` of each call whose user read that its video stopped, and not yet that it is
/// back. Newest last. The driver holds the one list.
#[derive(Default)]
pub(super) struct ToldVideoOutages(Mutex<VecDeque<String>>);

impl ToldVideoOutages {
    fn tell(&self, log_id: &str) {
        let mut told = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        told.retain(|known| known != log_id);
        told.push_back(log_id.to_owned());
        while told.len() > KEPT_VIDEO_OUTAGES {
            told.pop_front();
        }
    }

    /// Ends the call's outage and says whether the user was told of it.
    fn end(&self, log_id: &str) -> VideoOutage {
        let mut told = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = told.len();
        told.retain(|known| known != log_id);
        if told.len() == count {
            VideoOutage::Untold
        } else {
            VideoOutage::Told
        }
    }
}
