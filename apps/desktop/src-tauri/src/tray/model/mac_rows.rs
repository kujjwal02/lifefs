//! The rows about this Mac's setup: the Chrome extension's state, and each refused permission a
//! call needs, with the Settings row that fixes it (meeting-capture `crates/app/src/tray.rs:462-477`
//! and `:555-567` at 9ea7e3a).

use lifefs_permissions::PermissionState;

use super::{MenuEntry, TrayAction, action, text};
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

/// The extension's row. A row that needs the user opens the Settings row that installs it.
pub(super) fn extension_entry(shown: ExtensionShown) -> Option<MenuEntry> {
    let fix = TrayAction::OpenSettingsAt(SettingsPlace::Row(SettingsRow::ChromeExtension));
    match shown {
        ExtensionShown::Unread => None,
        ExtensionShown::Connected => Some(MenuEntry::Status(text::EXTENSION_CONNECTED.to_owned())),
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

/// A row for each refused permission, with the Settings row that holds its Grant button. No row
/// for any other answer: macOS asks at the first call, and an unreadable answer is not a refusal.
pub(super) fn refusal_entries(answers: PermissionAnswers) -> Vec<MenuEntry> {
    // The microphone, system audio and screen recording rows sit under call audio.
    let call_audio = SettingsPlace::Row(SettingsRow::CallAudio);
    [
        (answers.microphone, text::MICROPHONE_REFUSED, call_audio),
        (answers.system_audio, text::SYSTEM_AUDIO_REFUSED, call_audio),
        (
            answers.screen_recording,
            text::SCREEN_RECORDING_REFUSED,
            call_audio,
        ),
        (
            answers.accessibility,
            text::ACCESSIBILITY_REFUSED,
            SettingsPlace::Row(SettingsRow::SlackHuddle),
        ),
    ]
    .into_iter()
    .filter(|(answer, _, _)| is_refused(*answer))
    .map(|(_, words, place)| action(words, TrayAction::OpenSettingsAt(place), None))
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
