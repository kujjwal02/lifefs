//! The permissions the app uses and the answers macOS gives for them.

use serde::{Deserialize, Serialize};

/// A macOS privacy permission the app uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Recording the user's voice.
    Microphone,
    /// Recording other people from the call app (Core Audio process taps).
    SystemAudio,
    /// Recording the call window as video.
    ScreenRecording,
    /// Reading Slack huddle captions.
    Accessibility,
    /// Hearing a global hotkey.
    InputMonitoring,
    /// Matching meetings to calendar events.
    Calendar,
    /// Call prompts and processing notices.
    Notifications,
}

impl Permission {
    /// Every permission, in the order settings show them.
    pub const ALL: [Self; 7] = [
        Self::Microphone,
        Self::SystemAudio,
        Self::ScreenRecording,
        Self::Accessibility,
        Self::InputMonitoring,
        Self::Calendar,
        Self::Notifications,
    ];
}

/// A permission's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    /// Allowed.
    Granted,
    /// Refused; only System Settings can change it.
    Denied,
    /// Never asked; a request shows the system prompt.
    NotDetermined,
    /// The answer could not be read; an explicit request still works.
    Unknown,
}

/// One permission and its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionStatus {
    /// Which.
    pub permission: Permission,
    /// The answer.
    pub state: PermissionState,
}
