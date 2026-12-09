//! The Sources submenu: a check row per source, which pauses a source this Mac owns or opens the
//! Settings row of one the server owns. Google Calendar gets a row per account that reads its
//! calendar (meeting-capture `crates/app/src/tray.rs:634-657` at 9ea7e3a).

use lifefs_core::SourceKind;

use super::{Feed, MenuEntry, SwitchTo, TrayAction, TrayState, text};
use crate::device_pauses::DeviceSource;
use crate::server_replies::{ConnectionName, ConnectionStatus, GoogleAccountView, UseHealthView};
use crate::windows::{SettingsPlace, SettingsRow};

/// One Google account's calendar, as `GET /google/accounts` reports its health.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarAccount {
    email: String,
    health: CalendarHealth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalendarHealth {
    /// The account does not read its calendar: no row.
    Off,
    NeedsSignIn,
    /// On, with the scope held; no pull has used it yet.
    NotChecked,
    Healthy,
    Degraded,
    Paused,
}

impl CalendarAccount {
    #[must_use]
    pub fn of(account: &GoogleAccountView) -> Self {
        let health = match &account.calendar {
            UseHealthView::Off => CalendarHealth::Off,
            UseHealthView::NeedsSignIn { .. } => CalendarHealth::NeedsSignIn,
            UseHealthView::NotChecked => CalendarHealth::NotChecked,
            UseHealthView::Connection { status, .. } => match status {
                ConnectionStatus::Healthy { .. } => CalendarHealth::Healthy,
                ConnectionStatus::Degraded { .. } => CalendarHealth::Degraded,
                ConnectionStatus::NeedsAuth { .. } => CalendarHealth::NeedsSignIn,
                ConnectionStatus::Paused { .. } => CalendarHealth::Paused,
            },
        };
        Self {
            email: account.email.clone(),
            health,
        }
    }
}

/// A source's row as the menu shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceRowHealth {
    Healthy,
    Paused,
    NeedsAttention,
    /// The server has not answered, and this Mac has no pause for the source.
    Unknown,
}

pub(super) fn source_entries(state: &TrayState) -> Vec<MenuEntry> {
    // The Mac owns the pause of Meet and huddles; the server never holds it.
    // The meeting-capture import has no Settings row and no menu row. The server logs and
    // reports its health; the owner runs that import from the CLI.
    let row = |source: SourceKind, server: Option<ConnectionName>| {
        let settings_row = settings_row_of(source)?;
        let health = if state.paused_here.contains(&source) {
            SourceRowHealth::Paused
        } else {
            match server {
                None => SourceRowHealth::Unknown,
                Some(ConnectionName::Healthy) => SourceRowHealth::Healthy,
                Some(ConnectionName::Paused) => SourceRowHealth::Paused,
                Some(ConnectionName::NeedsAuth | ConnectionName::Degraded) => {
                    SourceRowHealth::NeedsAttention
                }
            }
        };
        Some(source_entry(source, settings_row, health))
    };
    let notice = match &state.sources {
        Feed::Read(listed) => {
            let shown: Vec<MenuEntry> = listed
                .iter()
                .flat_map(|(source, connection)| {
                    let source_row = || row(*source, Some(*connection)).into_iter().collect();
                    match source {
                        SourceKind::GoogleCalendar => {
                            calendar_entries(&state.calendar_accounts).unwrap_or_else(source_row)
                        }
                        SourceKind::Meet
                        | SourceKind::SlackHuddle
                        | SourceKind::CallAudio
                        | SourceKind::McLegacy => source_row(),
                    }
                })
                .collect();
            if shown.is_empty() {
                return vec![MenuEntry::Status(text::NO_SOURCES.to_owned())];
            }
            return shown;
        }
        Feed::Loading => text::LOADING.to_owned(),
        Feed::Failed(failure) => text::failure_text(*failure, state.own_server),
    };
    // Without the server, the sources this Mac can pause still show and still switch.
    std::iter::once(MenuEntry::Status(notice))
        .chain(
            DeviceSource::ALL
                .into_iter()
                .filter_map(|source| row(source.kind(), None)),
        )
        .collect()
}

fn source_entry(
    source: SourceKind,
    settings_row: SettingsRow,
    health: SourceRowHealth,
) -> MenuEntry {
    let suffix = match health {
        SourceRowHealth::Healthy | SourceRowHealth::Unknown => "",
        SourceRowHealth::Paused => text::SOURCE_PAUSED,
        SourceRowHealth::NeedsAttention => text::SOURCE_NEEDS_ATTENTION,
    };
    let is_switchable = DeviceSource::of(source).is_some();
    let action = match (is_switchable, health) {
        (false, _) => TrayAction::OpenSettingsAt(SettingsPlace::Row(settings_row)),
        (true, SourceRowHealth::Paused) => TrayAction::SwitchSource {
            source,
            to: SwitchTo::Resume,
        },
        (
            true,
            SourceRowHealth::Healthy | SourceRowHealth::NeedsAttention | SourceRowHealth::Unknown,
        ) => TrayAction::SwitchSource {
            source,
            to: SwitchTo::Pause,
        },
    };
    MenuEntry::Check {
        text: format!("{}{suffix}", text::source_name(source)),
        is_checked: health == SourceRowHealth::Healthy,
        action,
    }
}

/// A row per account that reads its calendar, each opening the Google row of Settings. `None`
/// before the accounts read, or with no account reading its calendar: the source row stays.
fn calendar_entries(accounts: &Feed<Vec<CalendarAccount>>) -> Option<Vec<MenuEntry>> {
    let Feed::Read(accounts) = accounts else {
        return None;
    };
    let entries: Vec<MenuEntry> = accounts
        .iter()
        .filter_map(|account| {
            let (suffix, is_checked) = match account.health {
                CalendarHealth::Off => return None,
                CalendarHealth::Healthy | CalendarHealth::NotChecked => ("", true),
                CalendarHealth::NeedsSignIn => (text::SOURCE_SIGN_IN_AGAIN, false),
                CalendarHealth::Degraded => (text::SOURCE_NEEDS_ATTENTION, false),
                CalendarHealth::Paused => (text::SOURCE_PAUSED, false),
            };
            Some(MenuEntry::Check {
                text: format!("{}{suffix}", text::calendar_account(&account.email)),
                is_checked,
                action: TrayAction::OpenSettingsAt(SettingsPlace::Row(SettingsRow::Google)),
            })
        })
        .collect();
    (!entries.is_empty()).then_some(entries)
}

/// The Settings row of a source. `None` for the meeting-capture import, which only the owner
/// runs, from the CLI, so the menu does not list it.
const fn settings_row_of(source: SourceKind) -> Option<SettingsRow> {
    match source {
        SourceKind::Meet => Some(SettingsRow::Meet),
        SourceKind::SlackHuddle => Some(SettingsRow::SlackHuddle),
        SourceKind::CallAudio => Some(SettingsRow::CallAudio),
        SourceKind::GoogleCalendar => Some(SettingsRow::Google),
        SourceKind::McLegacy => None,
    }
}
