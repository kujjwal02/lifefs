//! What the menu bar menu shows (decision 71), as a pure function of one `TrayState`. The menu is
//! rebuilt from this model whenever the model changes, so no menu item keeps state of its own.

mod action;
mod call_rows;
mod call_watch;
mod drive_row;
mod feed;
mod mac_rows;
mod note_rows;
mod overwrite_rows;
mod own_server;
mod pause_label;
mod recent_calls;
mod source_rows;
mod stopped_rows;
mod text;
mod upload_rows;

use std::collections::{BTreeMap, BTreeSet};

use lifefs_core::SourceKind;
use lifefs_settings::ServerZone;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::main_view_ids::MeetingId;
use crate::server_replies::ConnectionName;
use crate::uploads::UploadsStatus;

pub use self::action::{SwitchTo, TrayAction};
pub use self::call_rows::{AudioRow, CallNow, CallPhase, LiveCallRow};
pub use self::call_watch::CallWatch;
pub use self::drive_row::{ArchiveTally, DriveCopy, DriveRow, KeeperGrant};
pub use self::feed::{Feed, ReadFailure};
pub use self::mac_rows::{ExtensionShown, PermissionAnswers};
pub use self::note_rows::WaitingJobRow;
pub use self::overwrite_rows::{EditOverwrite, OverwriteRefusal};
pub use self::own_server::OwnServerShown;
pub use self::pause_label::PauseLabel;
pub use self::source_rows::CalendarAccount;
pub use self::text::step_name;
pub use crate::call_permissions::CallAudioHere;
use crate::call_permissions::{CallPermission, PermissionUse};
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
    /// Written only through `show_notes`, so a poll clears the overwrites it shows done.
    pub(in crate::tray) notes: Feed<Vec<NoteRow>>,
    /// The owner's presses of Overwrite my edits, by meeting, until the poll shows the note
    /// written or no longer held back by edits.
    edit_overwrites: Vec<(MeetingId, EditOverwrite)>,
    pub sources: Feed<Vec<(SourceKind, ConnectionName)>>,
    pub uploads: Feed<UploadsStatus>,
    /// Calls stopped from this menu, by what each Stop names. A poll that read the live calls
    /// before a stop can land after it, and the server may not know of the stop yet, so their
    /// rows stay hidden until a Resume, or until the Stop is no longer owed and neither this Mac
    /// nor the server holds its call.
    stopped_here: BTreeMap<StopKey, MenuStop>,
    /// The capture sessions on this Mac, read without the server (decision 118).
    mac_sessions: Vec<MacSession>,
    /// Jobs in `failed` at the last read, for Retry failed and each meeting's Retry.
    failed_jobs: Vec<note_rows::FailedJobRow>,
    /// Jobs in `waiting_retry` at the last read, for each meeting's next try.
    waiting_jobs: Vec<WaitingJobRow>,
    /// The calls that ended while this app ran, newest first.
    recent_calls: Vec<recent_calls::EndedCallRow>,
    pub paused_here: BTreeSet<SourceKind>,
    pub pause: PauseLabel,
    /// This Mac's answers for the permissions a call needs.
    pub permissions: PermissionAnswers,
    /// Read with the permissions: a refusal of call audio that is off gets no row.
    pub call_audio: CallAudioHere,
    pub extension: ExtensionShown,
    /// Each Google account's calendar, from the server.
    pub calendar_accounts: Feed<Vec<CalendarAccount>>,
    pub drive: DriveRow,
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
            edit_overwrites: Vec::new(),
            sources: Feed::Loading,
            uploads: Feed::Loading,
            stopped_here: BTreeMap::new(),
            mac_sessions: Vec::new(),
            failed_jobs: Vec::new(),
            waiting_jobs: Vec::new(),
            recent_calls: Vec::new(),
            paused_here: BTreeSet::new(),
            pause: PauseLabel::PauseAll,
            permissions: PermissionAnswers::UNREAD,
            call_audio: CallAudioHere::Records,
            extension: ExtensionShown::Unread,
            calendar_accounts: Feed::Loading,
            drive: DriveRow::Hidden,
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
    let mut entries = status_entries(state);
    entries.extend(stopped_rows::stopped_entries(state));
    entries.extend(call_rows::call_entries(state));
    entries.extend(mac_rows::extension_entry(state.extension));
    entries.extend(refusal_entries(state));
    entries.push(MenuEntry::Separator);
    let mut attention_entries = upload_rows::upload_entries(&state.uploads);
    attention_entries.extend(note_rows::retry_failed_entry(state));
    if !attention_entries.is_empty() {
        entries.extend(attention_entries);
        entries.push(MenuEntry::Separator);
    }
    entries.extend([
        action(text::OPEN_LIFEFS, TrayAction::OpenMain, Some("Cmd+O")),
        MenuEntry::Submenu {
            text: text::RECENT_NOTES.to_owned(),
            entries: note_rows::note_entries(state),
        },
    ]);
    // The two history lists sit together, so the status group above holds only the present.
    entries.extend(recent_calls::recent_calls_entry(state));
    entries.extend([
        MenuEntry::Separator,
        MenuEntry::Submenu {
            text: text::SOURCES.to_owned(),
            entries: source_rows::source_entries(state),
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
    ]);
    entries.extend(drive_row::drive_entry(&state.drive));
    entries.extend([
        MenuEntry::Separator,
        action(text::SETTINGS, TrayAction::OpenSettings, Some("Cmd+,")),
        action(
            text::INSPECTOR,
            TrayAction::OpenInspector,
            Some("Alt+Cmd+I"),
        ),
        action(text::SHOW_LOG_FILE, TrayAction::ShowLogFile, None),
    ]);
    entries.push(update_entry(&state.update));
    entries.push(MenuEntry::Separator);
    entries.push(action(text::QUIT, TrayAction::Quit, Some("Cmd+Q")));
    entries
}

/// The menu bar item's tooltip: the menu's status rows, the setup rows that need the user and
/// the Drive row, so a hover shows the call without a click.
#[must_use]
pub fn tooltip(state: &TrayState) -> String {
    let status_rows = status_entries(state).into_iter();
    let extension_row = mac_rows::is_extension_problem(state.extension)
        .then(|| mac_rows::extension_entry(state.extension))
        .flatten();
    let refusal_rows = refusal_entries(state).into_iter();
    let drive_row = drive_row::drive_entry(&state.drive);
    std::iter::once(text::TOOLTIP_HEADING.to_owned())
        .chain(
            status_rows
                .chain(extension_row)
                .chain(refusal_rows)
                .chain(drive_row)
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

/// The status rows, without a capture problem that a refusal row of `refusal_entries` already
/// names: a refused microphone reads as one row, not two.
fn status_entries(state: &TrayState) -> Vec<MenuEntry> {
    let refusals_shown: Vec<CallPermission> =
        mac_rows::refused_in_use(state.permissions, &state.paused_here, state.call_audio)
            .map(PermissionUse::permission)
            .collect();
    call_rows::status_entries(
        &state.call,
        state.own_server,
        &state.time_zone,
        &refusals_shown,
    )
}

fn refusal_entries(state: &TrayState) -> Vec<MenuEntry> {
    mac_rows::refusal_entries(state.permissions, &state.paused_here, state.call_audio)
}

impl TrayState {
    /// Whether a permission use the next call makes is refused and turns the icon amber.
    pub(in crate::tray) fn has_amber_refusal(&self) -> bool {
        mac_rows::refused_in_use(self.permissions, &self.paused_here, self.call_audio)
            .any(PermissionUse::is_amber)
    }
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

/// `text` cut to `max` graphemes, with an ellipsis when cut. A grapheme keeps an emoji or an
/// accented letter whole, so a cut never leaves half a character.
fn shorten(text: &str, max: usize) -> String {
    if text.graphemes(true).count() <= max {
        return text.to_owned();
    }
    let kept: String = text.graphemes(true).take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}
