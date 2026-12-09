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
    /// `PermissionUse` names what reads through it, per source.
    Accessibility,
}

impl CallPermission {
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

    /// The uses of the permission that the next call on this Mac makes. A refusal the next call
    /// never meets is no problem, as in meeting-capture, where the huddle reader and the capture
    /// helpers report a refusal only while they run.
    pub fn uses_on(
        self,
        paused_here: &BTreeSet<SourceKind>,
        call_audio: CallAudioHere,
    ) -> impl Iterator<Item = PermissionUse> + '_ {
        PermissionUse::ALL
            .into_iter()
            .filter(move |used| used.permission() == self && used.is_on(paused_here, call_audio))
    }

    /// Whether a use the next call makes requires the permission. An optional use alone, such
    /// as Meet tab video's press or huddle video, leaves a refusal as no problem.
    #[must_use]
    pub fn is_required(
        self,
        paused_here: &BTreeSet<SourceKind>,
        call_audio: CallAudioHere,
    ) -> bool {
        self.uses_on(paused_here, call_audio)
            .any(|used| used.need() == PermissionNeed::Required)
    }

    /// Whether any call needs the permission. A refusal of one that no call needs, such as
    /// Screen Recording for huddle video, never turns the icon amber, even mid-call
    /// (decision 149).
    #[must_use]
    pub fn has_required_use(self) -> bool {
        PermissionUse::ALL
            .into_iter()
            .any(|used| used.permission() == self && used.need() == PermissionNeed::Required)
    }
}

/// Whether a call loses its record without the permission, or only an extra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionNeed {
    Required,
    /// The call still records; the user does by hand what the permission did.
    Optional,
}

/// A part of a call that asks for one permission, named by the source that runs it. One
/// permission can have uses of both needs: Accessibility is required for huddles and optional
/// for Meet. Screen Recording has one use, huddle video, and it is optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionUse {
    /// Call audio records your voice for every device source.
    CallAudioMicrophone,
    /// Call audio records the other people for every device source.
    CallAudioSystemAudio,
    /// Huddle video records the Slack call window. Meet video comes from the tab.
    HuddleVideo,
    /// The huddle reader reads Slack captions (`huddle-captions` `mac/ax.rs`).
    HuddleCaptions,
    /// Meet tab video's key press (decision 91, `click_press`). Without it the user clicks once.
    MeetTabVideoPress,
}

impl PermissionUse {
    pub const ALL: [Self; 5] = [
        Self::CallAudioMicrophone,
        Self::CallAudioSystemAudio,
        Self::HuddleVideo,
        Self::HuddleCaptions,
        Self::MeetTabVideoPress,
    ];

    #[must_use]
    pub const fn permission(self) -> CallPermission {
        match self {
            Self::CallAudioMicrophone => CallPermission::Microphone,
            Self::CallAudioSystemAudio => CallPermission::SystemAudio,
            Self::HuddleVideo => CallPermission::ScreenRecording,
            Self::HuddleCaptions | Self::MeetTabVideoPress => CallPermission::Accessibility,
        }
    }

    #[must_use]
    pub const fn need(self) -> PermissionNeed {
        match self {
            Self::CallAudioMicrophone | Self::CallAudioSystemAudio | Self::HuddleCaptions => {
                PermissionNeed::Required
            }
            // The huddle still records its audio and captions without its video (decision 149).
            Self::HuddleVideo | Self::MeetTabVideoPress => PermissionNeed::Optional,
        }
    }

    /// Whether the next call on this Mac makes this use.
    #[must_use]
    pub fn is_on(self, paused_here: &BTreeSet<SourceKind>, call_audio: CallAudioHere) -> bool {
        let runs = |source: DeviceSource| !paused_here.contains(&source.kind());
        match self {
            // Call audio follows the pause of its source (decision 72), so with every device
            // source paused no next call records audio either.
            Self::CallAudioMicrophone | Self::CallAudioSystemAudio => match call_audio {
                CallAudioHere::Records => DeviceSource::ALL.into_iter().any(runs),
                CallAudioHere::Off => false,
            },
            // Huddle video records only beside call audio.
            Self::HuddleVideo => match call_audio {
                CallAudioHere::Records => runs(DeviceSource::SlackHuddle),
                CallAudioHere::Off => false,
            },
            // The caption reader and the tab video press run without call audio.
            Self::HuddleCaptions => runs(DeviceSource::SlackHuddle),
            Self::MeetTabVideoPress => runs(DeviceSource::Meet),
        }
    }
}
