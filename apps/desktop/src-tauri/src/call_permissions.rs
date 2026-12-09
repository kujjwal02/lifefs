//! Which macOS permissions the next call on this Mac asks for. The tray's refusal rows and the
//! Settings permission rows read this one rule, so the menu and Settings never disagree on
//! whether a refusal matters.

use std::collections::BTreeSet;
use std::sync::Arc;

use lifefs_core::SourceKind;
use lifefs_detectors::Problem;
use tauri::{AppHandle, Manager as _};

use crate::capture::CaptureDriver;
use crate::device_pauses::{DevicePauses, DeviceSource};

/// Whether call audio capture started in this run. Decision 72 gives call audio no switch of its
/// own: it is off when the capture helper or its supervisor did not start, and `is_used` adds the
/// pause of every device source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAudioHere {
    Records,
    Off,
}

impl CallAudioHere {
    /// Capture starts once, before the first read, so a missing driver means call audio is off
    /// for this run.
    pub fn of_run(app: &AppHandle) -> Self {
        if app.try_state::<Arc<CaptureDriver>>().is_some() {
            Self::Records
        } else {
            Self::Off
        }
    }
}

/// The device sources paused on this Mac. With no pause store no call can start, so every device
/// source counts as paused, as an unread outbox does.
pub fn paused_here(app: &AppHandle) -> BTreeSet<SourceKind> {
    let pauses = app.try_state::<Arc<DevicePauses>>();
    DeviceSource::ALL
        .into_iter()
        .filter(|source| pauses.as_ref().is_none_or(|held| held.is_paused(*source)))
        .map(DeviceSource::kind)
        .collect()
}

/// A permission a call on this Mac needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPermission {
    Microphone,
    SystemAudio,
    ScreenRecording,
    /// The huddle reader reads Slack captions through Accessibility (`huddle-captions` `mac/ax.rs`),
    /// and the Meet tab video press posts its key with it (`click_press`).
    Accessibility,
}

impl CallPermission {
    pub const ALL: [Self; 4] = [
        Self::Microphone,
        Self::SystemAudio,
        Self::ScreenRecording,
        Self::Accessibility,
    ];

    /// The permission whose refusal a capture problem reports. The menu leaves such a problem
    /// out while the permission's own row shows, so one refusal reads as one row.
    #[must_use]
    pub const fn refused_by(problem: Problem) -> Option<Self> {
        match problem {
            Problem::MicPermissionRefused => Some(Self::Microphone),
            Problem::AudioCapturePermissionRefused => Some(Self::SystemAudio),
            Problem::ScreenRecordingRefused => Some(Self::ScreenRecording),
            Problem::MeetCaptionsOff
            | Problem::MeetCaptionsUnavailable
            | Problem::CaptionParseFailures
            | Problem::CaptionsSilent
            | Problem::NoCaptions
            | Problem::ExtensionDisconnected
            | Problem::MeetPageAway
            | Problem::HuddleCaptionsOff
            | Problem::HuddleCaptionsUnreadable
            | Problem::MicLost
            | Problem::MicDigitalSilence
            | Problem::RemoteLost
            | Problem::RemoteDigitalSilence
            | Problem::AudioHelperDown
            | Problem::AudioNotResumed
            | Problem::VideoHelperDown
            | Problem::VideoStreamLost => None,
        }
    }

    /// Whether the next call on this Mac asks for the permission. A refusal the next call never
    /// meets is no problem, as in meeting-capture, where the huddle reader and the capture
    /// helpers report a refusal only while they run.
    #[must_use]
    pub fn is_used(self, paused_here: &BTreeSet<SourceKind>, call_audio: CallAudioHere) -> bool {
        match self {
            // Call audio follows the pause of its source (decision 72), so with every device
            // source paused no next call records audio either.
            Self::Microphone | Self::SystemAudio => match call_audio {
                CallAudioHere::Records => DeviceSource::ALL
                    .into_iter()
                    .any(|source| !paused_here.contains(&source.kind())),
                CallAudioHere::Off => false,
            },
            // Only huddle video asks for Screen Recording, and only beside recording call audio.
            // Meet video comes from the tab.
            Self::ScreenRecording => match call_audio {
                CallAudioHere::Records => !paused_here.contains(&DeviceSource::SlackHuddle.kind()),
                CallAudioHere::Off => false,
            },
            // The huddle reader reads Slack captions through it, and Meet tab video's press posts
            // its key with it (decision 91). Neither waits on call audio.
            Self::Accessibility => DeviceSource::ALL
                .into_iter()
                .any(|source| !paused_here.contains(&source.kind())),
        }
    }
}
