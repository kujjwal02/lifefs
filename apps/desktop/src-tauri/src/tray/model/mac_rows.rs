//! The rows about this Mac's setup: the Chrome extension's state, and each refused permission a
//! call needs, with the Settings row that fixes it (meeting-capture `crates/app/src/tray.rs:462-477`
//! and `:555-567` at 9ea7e3a).

use std::collections::BTreeSet;

use lifefs_core::SourceKind;
use lifefs_permissions::PermissionState;

use super::{MenuEntry, TrayAction, action, text};
use crate::call_permissions::{CallAudioHere, CallPermission, PermissionNeed, PermissionUse};
use crate::setup_facts::extension_status::ExtensionStatus;
use crate::windows::{SettingsPlace, SettingsRow};

/// The answers of the permissions a call needs, read without a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionAnswers {
    pub microphone: PermissionState,
    pub system_audio: PermissionState,
    /// A refusal records calls without video and says so nowhere else.
    pub screen_recording: PermissionState,
    /// Slack huddle captions are read, and Meet tab video's key is pressed, through Accessibility.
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

impl CallPermission {
    const fn answer(self, answers: PermissionAnswers) -> PermissionState {
        match self {
            Self::Microphone => answers.microphone,
            Self::SystemAudio => answers.system_audio,
            Self::ScreenRecording => answers.screen_recording,
            Self::Accessibility => answers.accessibility,
        }
    }
}

/// The tray's view of a refused permission use: icon colour, row words and fix.
impl PermissionUse {
    /// Whether a refusal turns the icon amber. Only a required use does (decision 145), and
    /// decision 138 leaves system audio out, so its refusal shows only as a row.
    pub(super) const fn is_amber(self) -> bool {
        match self.need() {
            PermissionNeed::Optional => false,
            PermissionNeed::Required => match self {
                Self::CallAudioMicrophone | Self::HuddleVideo | Self::HuddleCaptions => true,
                Self::CallAudioSystemAudio | Self::MeetTabVideoPress => false,
            },
        }
    }

    const fn refusal_words(self) -> &'static str {
        match self {
            Self::CallAudioMicrophone => text::MICROPHONE_REFUSED,
            Self::CallAudioSystemAudio => text::SYSTEM_AUDIO_REFUSED,
            Self::HuddleVideo => text::SCREEN_RECORDING_REFUSED,
            Self::HuddleCaptions => text::HUDDLE_ACCESSIBILITY_REFUSED,
            Self::MeetTabVideoPress => text::MEET_ACCESSIBILITY_REFUSED,
        }
    }

    /// The Settings row that lists the permission under the source that uses it.
    const fn settings_row(self) -> SettingsRow {
        match self {
            Self::CallAudioMicrophone | Self::CallAudioSystemAudio | Self::HuddleVideo => {
                SettingsRow::CallAudio
            }
            Self::HuddleCaptions => SettingsRow::SlackHuddle,
            Self::MeetTabVideoPress => SettingsRow::Meet,
        }
    }
}

/// The refused permission uses the next call on this Mac makes. An answer other than a refusal
/// is no problem: macOS asks at the first call, and an unreadable answer is not a refusal.
pub(super) fn refused_in_use(
    answers: PermissionAnswers,
    paused_here: &BTreeSet<SourceKind>,
    call_audio: CallAudioHere,
) -> impl Iterator<Item = PermissionUse> {
    PermissionUse::ALL.into_iter().filter(move |used| {
        used.is_on(paused_here, call_audio) && is_refused(used.permission().answer(answers))
    })
}

/// A row for each refused permission use the next call makes, opening the Settings row that
/// lists the permission under its source.
pub(super) fn refusal_entries(
    answers: PermissionAnswers,
    paused_here: &BTreeSet<SourceKind>,
    call_audio: CallAudioHere,
) -> Vec<MenuEntry> {
    refused_in_use(answers, paused_here, call_audio)
        .map(|used| {
            let fix = SettingsPlace::Row(used.settings_row());
            action(used.refusal_words(), TrayAction::OpenSettingsAt(fix), None)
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
