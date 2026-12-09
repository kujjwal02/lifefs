//! The rows about this Mac's setup: the Chrome extension's state, and each refused permission a
//! call needs, with the Settings row that fixes it (meeting-capture `crates/app/src/tray.rs:462-477`
//! and `:555-567` at 9ea7e3a).

use std::collections::BTreeSet;

use lifefs_core::SourceKind;
use lifefs_permissions::PermissionState;

use super::{MenuEntry, TrayAction, action, text};
use crate::device_pauses::DeviceSource;
use crate::setup_facts::extension_status::ExtensionStatus;
use crate::windows::{SettingsPlace, SettingsRow};

/// The answers of the permissions a call needs, read without a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionAnswers {
    pub microphone: PermissionState,
    pub system_audio: PermissionState,
    /// A refusal records calls without video and says so nowhere else.
    pub screen_recording: PermissionState,
    /// Slack huddle captions are read through Accessibility.
    pub accessibility: PermissionState,
}

impl PermissionAnswers {
    pub const UNREAD: Self = Self {
        microphone: PermissionState::Unknown,
        system_audio: PermissionState::Unknown,
        screen_recording: PermissionState::Unknown,
        accessibility: PermissionState::Unknown,
    };
}

/// The Chrome extension as the menu shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionShown {
    /// Not read yet, or the outbox row did not read: no row.
    Unread,
    Connected,
    /// The extension never said hello on this Mac.
    NeverSeen,
    /// Nothing from the extension for 35 minutes.
    Silent,
    /// The extension speaks another native protocol than this app.
    ProtocolDiffers,
}

impl ExtensionShown {
    #[must_use]
    pub const fn of(status: &ExtensionStatus) -> Self {
        match status {
            ExtensionStatus::NeverSeen => Self::NeverSeen,
            ExtensionStatus::Connected { .. } => Self::Connected,
            ExtensionStatus::Stale { .. } => Self::Silent,
            ExtensionStatus::VersionMismatch { .. } => Self::ProtocolDiffers,
        }
    }
}

/// The extension's row, only while it needs the user: the status group holds what needs the
/// user, so a connected extension has no row. The row opens the Settings row that installs it.
pub(super) fn extension_entry(shown: ExtensionShown) -> Option<MenuEntry> {
    let fix = TrayAction::OpenSettingsAt(SettingsPlace::Row(SettingsRow::ChromeExtension));
    match shown {
        ExtensionShown::Unread | ExtensionShown::Connected => None,
        ExtensionShown::NeverSeen => Some(action(text::EXTENSION_NEVER_SEEN, fix, None)),
        ExtensionShown::Silent => Some(action(text::EXTENSION_SILENT, fix, None)),
        ExtensionShown::ProtocolDiffers => {
            Some(action(text::EXTENSION_PROTOCOL_DIFFERS, fix, None))
        }
    }
}

/// Whether the extension's row asks the user to act, so the tooltip shows it.
pub(super) const fn is_extension_problem(shown: ExtensionShown) -> bool {
    match shown {
        ExtensionShown::Unread | ExtensionShown::Connected => false,
        ExtensionShown::NeverSeen | ExtensionShown::Silent | ExtensionShown::ProtocolDiffers => {
            true
        }
    }
}

/// Whether call audio capture started in this run. Decision 72 gives call audio no switch of its
/// own: it is off when the capture helper or its supervisor did not start, and `is_used` adds the
/// pause of every device source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAudioHere {
    Records,
    Off,
}

/// A permission a call on this Mac needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallPermission {
    Microphone,
    SystemAudio,
    ScreenRecording,
    Accessibility,
}

impl CallPermission {
    const ALL: [Self; 4] = [
        Self::Microphone,
        Self::SystemAudio,
        Self::ScreenRecording,
        Self::Accessibility,
    ];

    const fn answer(self, answers: PermissionAnswers) -> PermissionState {
        match self {
            Self::Microphone => answers.microphone,
            Self::SystemAudio => answers.system_audio,
            Self::ScreenRecording => answers.screen_recording,
            Self::Accessibility => answers.accessibility,
        }
    }

    /// Whether the next call on this Mac asks for the permission. A refusal the next call never
    /// meets is no problem, so it gets no row and no amber icon, as in meeting-capture, where the
    /// huddle reader and the capture helpers report a refusal only while they run.
    fn is_used(self, paused_here: &BTreeSet<SourceKind>, call_audio: CallAudioHere) -> bool {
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
            Self::Accessibility => !paused_here.contains(&SourceKind::SlackHuddle),
        }
    }

    /// Whether a refusal turns the icon amber. Decision 138 names Screen Recording, the
    /// microphone and Accessibility, so a system audio refusal shows only as a row.
    pub(super) const fn is_amber(self) -> bool {
        match self {
            Self::Microphone | Self::ScreenRecording | Self::Accessibility => true,
            Self::SystemAudio => false,
        }
    }

    const fn refusal_words(self) -> &'static str {
        match self {
            Self::Microphone => text::MICROPHONE_REFUSED,
            Self::SystemAudio => text::SYSTEM_AUDIO_REFUSED,
            Self::ScreenRecording => text::SCREEN_RECORDING_REFUSED,
            Self::Accessibility => text::ACCESSIBILITY_REFUSED,
        }
    }

    /// The Settings row that holds the permission's Grant button.
    const fn settings_row(self) -> SettingsRow {
        match self {
            Self::Microphone | Self::SystemAudio | Self::ScreenRecording => SettingsRow::CallAudio,
            Self::Accessibility => SettingsRow::SlackHuddle,
        }
    }
}

/// The refused permissions the next call on this Mac asks for. An answer other than a refusal
/// is no problem: macOS asks at the first call, and an unreadable answer is not a refusal.
pub(super) fn refused_in_use(
    answers: PermissionAnswers,
    paused_here: &BTreeSet<SourceKind>,
    call_audio: CallAudioHere,
) -> impl Iterator<Item = CallPermission> {
    CallPermission::ALL.into_iter().filter(move |permission| {
        permission.is_used(paused_here, call_audio) && is_refused(permission.answer(answers))
    })
}

/// A row for each refused permission the next call asks for, opening the Settings row that holds
/// its Grant button.
pub(super) fn refusal_entries(
    answers: PermissionAnswers,
    paused_here: &BTreeSet<SourceKind>,
    call_audio: CallAudioHere,
) -> Vec<MenuEntry> {
    refused_in_use(answers, paused_here, call_audio)
        .map(|permission| {
            let fix = SettingsPlace::Row(permission.settings_row());
            action(
                permission.refusal_words(),
                TrayAction::OpenSettingsAt(fix),
                None,
            )
        })
        .collect()
}

const fn is_refused(answer: PermissionState) -> bool {
    match answer {
        PermissionState::Denied => true,
        PermissionState::Granted | PermissionState::NotDetermined | PermissionState::Unknown => {
            false
        }
    }
}
