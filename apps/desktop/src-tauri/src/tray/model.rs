//! What the menu bar menu shows (decision 71), as a pure function of one `TrayState`. The menu is
//! rebuilt from this model whenever the model changes, so no menu item keeps state of its own.

mod action;
mod call_rows;
mod call_watch;
mod feed;
mod own_server;
mod pause_label;
mod text;
mod upload_rows;

use std::collections::{BTreeMap, BTreeSet};

use lifefs_core::SourceKind;
use lifefs_permissions::PermissionState;
use lifefs_settings::ServerZone;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::device_pauses::DeviceSource;
use crate::main_view_ids::MeetingId;
use crate::server_replies::ConnectionName;
use crate::uploads::UploadsStatus;
use crate::windows::{SettingsPlace, SettingsRow};

pub use self::action::{SwitchTo, TrayAction};
pub use self::call_rows::{AudioRow, CallNow, CallPhase, LiveCallRow};
pub use self::call_watch::CallWatch;
pub use self::feed::{Feed, ReadFailure};
pub use self::own_server::OwnServerShown;
pub use self::pause_label::PauseLabel;
use crate::call_stop::StopKey;
use crate::call_stop::mac_sessions::MacSession;
use crate::call_stop::owed_stops::MenuStop;
use crate::server::NoteProgress;

/// macOS widens a menu to its longest row, so long titles are cut to keep the menu narrow.
const STATUS_TITLE_CHARS: usize = 24;
const NOTE_TITLE_CHARS: usize = 40;

/// One of the last notes. The note's file path stays out: the row opens the meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRow {
    pub meeting_id: MeetingId,
    pub title: String,
    pub progress: NoteProgress,
}

/// The menu's update row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOffer {
    /// A dev build, or a build with no update address.
    Off,
    /// "Check for updates".
    CheckOffered,
    Checking,
    Ready {
        version: String,
    },
    Installing,
}

/// Everything the menu shows. Server rows and `uploads` come from the 10 s poll; `paused_here`
/// and `pause` come from the pauses on this Mac, which judge each new call (decision 72).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayState {
    /// Written only through `show_calls`, so a stopped call stays hidden.
    pub(in crate::tray) call: Feed<CallNow>,
    /// The calls of the last read the server answered, so Stop stays in the menu while the
    /// server is down or slow: the Mac stops without it.
    last_live: CallNow,
    /// The calls of the last read the server answered, stopped ones included, so a Stop row of
    /// a call the server still lists stays while it does.
    last_listed: CallNow,
    pub notes: Feed<Vec<NoteRow>>,
    pub sources: Feed<Vec<(SourceKind, ConnectionName)>>,
    pub uploads: Feed<UploadsStatus>,
    /// Calls stopped from this menu, by what each Stop names. A poll that read the live calls
    /// before a stop can land after it, and the server may not know of the stop yet, so their
    /// rows stay hidden until a Resume, or until the Stop is no longer owed and neither this Mac
    /// nor the server holds its call.
    stopped_here: BTreeMap<StopKey, MenuStop>,
    /// The capture sessions on this Mac, read without the server (decision 118).
    mac_sessions: Vec<MacSession>,
    /// Jobs in `failed` at the last read, for Retry failed.
    failed_jobs: u32,
    pub paused_here: BTreeSet<SourceKind>,
    pub pause: PauseLabel,
    /// This Mac's Screen Recording answer. A refusal records calls without video and says so
    /// nowhere else.
    pub screen_recording: PermissionState,
    /// This Mac's Microphone and Accessibility answers. A refusal turns the icon amber, since
    /// the next call may not record (decision 138).
    pub microphone: PermissionState,
    pub accessibility: PermissionState,
    pub update: UpdateOffer,
    /// The app's own server, so a failed read says it is starting rather than unreachable.
    pub own_server: OwnServerShown,
    /// The zone the rows show times in: the server's, as the settings file caches it.
    pub time_zone: ServerZone,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            call: Feed::Loading,
            last_live: CallNow::Idle,
            last_listed: CallNow::Idle,
            notes: Feed::Loading,
            sources: Feed::Loading,
            uploads: Feed::Loading,
            stopped_here: BTreeMap::new(),
            mac_sessions: Vec::new(),
            failed_jobs: 0,
            paused_here: BTreeSet::new(),
            pause: PauseLabel::PauseAll,
            screen_recording: PermissionState::Unknown,
            microphone: PermissionState::Unknown,
            accessibility: PermissionState::Unknown,
            update: UpdateOffer::Off,
            own_server: OwnServerShown::NotRun,
            time_zone: ServerZone::utc(),
        }
    }
}

/// One row of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A disabled line of text.
    Status(String),
    Separator,
    Action {
        text: String,
        action: TrayAction,
        accelerator: Option<&'static str>,
    },
    Check {
        text: String,
        is_checked: bool,
        action: TrayAction,
    },
    Submenu {
        text: String,
        entries: Vec<MenuEntry>,
    },
}

fn action(text: &str, action: TrayAction, accelerator: Option<&'static str>) -> MenuEntry {
    MenuEntry::Action {
        text: text.to_owned(),
        action,
        accelerator,
    }
}

/// The whole menu for `state`.
#[must_use]
pub fn menu(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = call_rows::status_entries(&state.call, state.own_server, &state.time_zone);
    entries.extend(call_rows::stopped_entries(state));
    entries.extend(call_rows::call_entries(state));
    entries.extend(screen_recording_entry(state.screen_recording));
    entries.push(MenuEntry::Separator);
    let mut attention_entries = upload_rows::upload_entries(&state.uploads);
    attention_entries.extend(upload_rows::retry_failed_entry(state.failed_jobs));
    if !attention_entries.is_empty() {
        entries.extend(attention_entries);
        entries.push(MenuEntry::Separator);
    }
    entries.extend([
        action(text::OPEN_LIFEFS, TrayAction::OpenMain, Some("Cmd+O")),
        MenuEntry::Submenu {
            text: text::RECENT_NOTES.to_owned(),
            entries: note_entries(&state.notes, state.own_server),
        },
        MenuEntry::Separator,
        MenuEntry::Submenu {
            text: text::SOURCES.to_owned(),
            entries: source_entries(&state.sources, &state.paused_here, state.own_server),
        },
        action(
            text::pause_label(state.pause),
            TrayAction::SwitchAll(if state.pause.is_resume() {
                SwitchTo::Resume
            } else {
                SwitchTo::Pause
            }),
            None,
        ),
        MenuEntry::Separator,
        action(text::SETTINGS, TrayAction::OpenSettings, Some("Cmd+,")),
        action(
            text::INSPECTOR,
            TrayAction::OpenInspector,
            Some("Alt+Cmd+I"),
        ),
    ]);
    entries.push(update_entry(&state.update));
    entries.push(MenuEntry::Separator);
    entries.push(action(text::QUIT, TrayAction::Quit, Some("Cmd+Q")));
    entries
}

/// The menu bar item's tooltip: the menu's status rows, so a hover shows the call without a
/// click.
#[must_use]
pub fn tooltip(state: &TrayState) -> String {
    let status_rows =
        call_rows::status_entries(&state.call, state.own_server, &state.time_zone).into_iter();
    let refusal_rows = screen_recording_entry(state.screen_recording).into_iter();
    std::iter::once(text::TOOLTIP_HEADING.to_owned())
        .chain(
            status_rows
                .chain(refusal_rows)
                .filter_map(|entry| match entry {
                    MenuEntry::Status(text) | MenuEntry::Action { text, .. } => Some(text),
                    MenuEntry::Separator | MenuEntry::Check { .. } | MenuEntry::Submenu { .. } => {
                        None
                    }
                }),
        )
        .collect::<Vec<_>>()
        .join("\n")
}

fn update_entry(offer: &UpdateOffer) -> MenuEntry {
    match offer {
        UpdateOffer::Off => MenuEntry::Status(text::UPDATES_OFF.to_owned()),
        UpdateOffer::CheckOffered => {
            action(text::CHECK_FOR_UPDATES, TrayAction::CheckForUpdates, None)
        }
        UpdateOffer::Checking => MenuEntry::Status(text::CHECKING_FOR_UPDATES.to_owned()),
        UpdateOffer::Ready { version } => MenuEntry::Action {
            text: text::install_update(version),
            action: TrayAction::InstallUpdate,
            accelerator: None,
        },
        UpdateOffer::Installing => MenuEntry::Status(text::INSTALLING_UPDATE.to_owned()),
    }
}

fn note_entries(notes: &Feed<Vec<NoteRow>>, own_server: OwnServerShown) -> Vec<MenuEntry> {
    let mut entries = match notes {
        Feed::Loading => vec![MenuEntry::Status(text::LOADING.to_owned())],
        Feed::Failed(failure) => vec![MenuEntry::Status(text::failure_text(*failure, own_server))],
        Feed::Read(rows) if rows.is_empty() => vec![MenuEntry::Status(text::NO_NOTES.to_owned())],
        Feed::Read(rows) => rows
            .iter()
            .map(|row| MenuEntry::Action {
                text: text::note_row(&shorten(&row.title, NOTE_TITLE_CHARS), row.progress),
                action: TrayAction::OpenMeeting(row.meeting_id.clone()),
                accelerator: None,
            })
            .collect(),
    };
    entries.push(MenuEntry::Separator);
    entries.push(action(
        text::OPEN_NOTES_FOLDER,
        TrayAction::OpenNotesFolder,
        None,
    ));
    entries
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

fn source_entries(
    sources: &Feed<Vec<(SourceKind, ConnectionName)>>,
    paused_here: &BTreeSet<SourceKind>,
    own_server: OwnServerShown,
) -> Vec<MenuEntry> {
    // The Mac owns the pause of Meet and huddles; the server never holds it.
    // The meeting-capture import has no Settings row and no menu row. The server logs and
    // reports its health; the owner runs that import from the CLI.
    let row = |source: SourceKind, server: Option<ConnectionName>| {
        let settings_row = settings_row_of(source)?;
        let health = if paused_here.contains(&source) {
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
    let notice = match sources {
        Feed::Read(listed) => {
            let shown: Vec<MenuEntry> = listed
                .iter()
                .filter_map(|(source, connection)| row(*source, Some(*connection)))
                .collect();
            if shown.is_empty() {
                return vec![MenuEntry::Status(text::NO_SOURCES.to_owned())];
            }
            return shown;
        }
        Feed::Loading => text::LOADING.to_owned(),
        Feed::Failed(failure) => text::failure_text(*failure, own_server),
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

/// A refused Screen Recording, with the way to fix it. No row for any other answer: macOS asks at
/// the first call, and an unreadable answer is not a refusal.
fn screen_recording_entry(answer: PermissionState) -> Option<MenuEntry> {
    match answer {
        PermissionState::Denied => Some(action(
            text::SCREEN_RECORDING_REFUSED,
            // Screen recording sits under call audio.
            TrayAction::OpenSettingsAt(SettingsPlace::Row(SettingsRow::CallAudio)),
            None,
        )),
        PermissionState::Granted | PermissionState::NotDetermined | PermissionState::Unknown => {
            None
        }
    }
}

/// `text` cut to `max` graphemes, with an ellipsis when cut. A grapheme keeps an emoji or an
/// accented letter whole, so a cut never leaves half a character.
fn shorten(text: &str, max: usize) -> String {
    if text.graphemes(true).count() <= max {
        return text.to_owned();
    }
    let kept: String = text.graphemes(true).take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}
