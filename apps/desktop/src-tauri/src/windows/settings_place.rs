//! Where Settings opens: a pane, or one row of a pane. The tray's Needs attention rows, the
//! notifications and the Setup checklist each open the row that holds the fix.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsPane {
    Setup,
    Accounts,
    Recording,
    Notes,
    Storage,
    General,
    Advanced,
}

impl SettingsPane {
    pub const ALL: [Self; 7] = [
        Self::Setup,
        Self::Accounts,
        Self::Recording,
        Self::Notes,
        Self::Storage,
        Self::General,
        Self::Advanced,
    ];

    /// The pane's name in the page's query string, the launch flag and menu item ids. It matches
    /// the serde name, which the webview reads back.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Accounts => "accounts",
            Self::Recording => "recording",
            Self::Notes => "notes",
            Self::Storage => "storage",
            Self::General => "general",
            Self::Advanced => "advanced",
        }
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|pane| pane.name() == name)
    }
}

/// A Settings row that something outside its pane links to. Each row lives in one pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsRow {
    /// Call audio, with the microphone, system audio and screen recording rows under it.
    CallAudio,
    Meet,
    SlackHuddle,
    SpeechModel,
    ChromeExtension,
    Google,
    NotesAi,
    Server,
}

impl SettingsRow {
    #[must_use]
    pub const fn pane(self) -> SettingsPane {
        match self {
            Self::CallAudio
            | Self::Meet
            | Self::SlackHuddle
            | Self::SpeechModel
            | Self::ChromeExtension => SettingsPane::Recording,
            Self::Google => SettingsPane::Accounts,
            Self::NotesAi => SettingsPane::Notes,
            Self::Server => SettingsPane::Advanced,
        }
    }

    /// The row's name in the page's query string and menu item ids, as serde names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::CallAudio => "call-audio",
            Self::Meet => "meet",
            Self::SlackHuddle => "slack-huddle",
            Self::SpeechModel => "speech-model",
            Self::ChromeExtension => "chrome-extension",
            Self::Google => "google",
            Self::NotesAi => "notes-ai",
            Self::Server => "server",
        }
    }
}

/// Where Settings opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPlace {
    /// The top of a pane.
    Pane(SettingsPane),
    /// A pane scrolled to one of its rows.
    Row(SettingsRow),
}

impl SettingsPlace {
    #[must_use]
    pub const fn pane(self) -> SettingsPane {
        match self {
            Self::Pane(pane) => pane,
            Self::Row(row) => row.pane(),
        }
    }

    #[must_use]
    pub const fn row(self) -> Option<SettingsRow> {
        match self {
            Self::Pane(_) => None,
            Self::Row(row) => Some(row),
        }
    }

    /// The place's query string, appended to the page URL.
    #[must_use]
    pub fn query(self) -> String {
        match self {
            Self::Pane(pane) => format!("&pane={}", pane.name()),
            Self::Row(row) => format!("&pane={}&row={}", row.pane().name(), row.name()),
        }
    }

    /// The menu item id part: the pane, then the row when there is one.
    #[must_use]
    pub fn menu_name(self) -> String {
        match self {
            Self::Pane(pane) => pane.name().to_owned(),
            Self::Row(row) => format!("{}-{}", row.pane().name(), row.name()),
        }
    }
}

impl From<SettingsPane> for SettingsPlace {
    fn from(pane: SettingsPane) -> Self {
        Self::Pane(pane)
    }
}

impl From<SettingsRow> for SettingsPlace {
    fn from(row: SettingsRow) -> Self {
        Self::Row(row)
    }
}

/// Asks an open Settings window to show a pane, scrolled to `row` when it names one.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct ShowSettingsPane {
    pub pane: SettingsPane,
    pub row: Option<SettingsRow>,
}

impl From<SettingsPlace> for ShowSettingsPane {
    fn from(place: SettingsPlace) -> Self {
        Self {
            pane: place.pane(),
            row: place.row(),
        }
    }
}
