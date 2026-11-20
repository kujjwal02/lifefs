//! What the menu bar menu shows (decision 71), as a pure function of one `TrayState`. The menu is
//! rebuilt from this model whenever the model changes, so no menu item keeps state of its own.

use std::collections::BTreeSet;

use jiff::Timestamp;
use lifefs_core::SourceKind;

use crate::main_view_ids::MeetingId;
use crate::pause_menu::PauseLabel;
use crate::server::SourceConnection;
use crate::source_switches::switchable;

/// macOS widens a menu to its longest row, so long titles are cut to keep the menu narrow.
const STATUS_TITLE_CHARS: usize = 24;
const NOTE_TITLE_CHARS: usize = 40;

/// One server read as the menu last saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed<T> {
    /// No answer yet since the app started.
    Loading,
    /// The last read failed.
    Unreachable,
    Read(T),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallNow {
    Idle,
    Live(LiveCallRow),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCallRow {
    pub phase: CallPhase,
    pub title: Option<String>,
    pub started_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    Detected,
    Recording,
    Paused,
}

/// One of the last notes. The note's file path stays out: the row opens the meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRow {
    pub meeting_id: MeetingId,
    pub title: String,
    pub progress: NoteProgress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteProgress {
    Ready,
    Writing,
    TooShort,
    SummaryFailed,
    NoteFailed,
}

/// Whether the menu offers an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOffer {
    NoneReady,
    Ready { version: String },
}

/// Everything the menu shows. Server rows come from the 10 s poll; `paused_here` and `pause`
/// come from the switch log on this Mac, which the capture gates read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayState {
    pub call: Feed<CallNow>,
    pub notes: Feed<Vec<NoteRow>>,
    pub sources: Feed<Vec<(SourceKind, SourceConnection)>>,
    pub paused_here: BTreeSet<SourceKind>,
    pub pause: PauseLabel,
    pub update: UpdateOffer,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            call: Feed::Loading,
            notes: Feed::Loading,
            sources: Feed::Loading,
            paused_here: BTreeSet::new(),
            pause: PauseLabel::PauseAll,
            update: UpdateOffer::NoneReady,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchTo {
    Pause,
    Resume,
}

/// What a click on a menu row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    OpenMain,
    OpenMeeting(MeetingId),
    OpenNotesFolder,
    SwitchSource { source: SourceKind, to: SwitchTo },
    OpenSourceSettings,
    TogglePauseAll,
    OpenSettings,
    OpenInspector,
    InstallUpdate,
    Quit,
}

impl TrayAction {
    /// The menu item id. It names the action, not the row's place, so a click on a menu built
    /// before a rebuild still finds the same action.
    #[must_use]
    pub fn menu_id(&self) -> String {
        match self {
            Self::OpenMain => "main".to_owned(),
            Self::OpenMeeting(meeting_id) => format!("meeting:{}", meeting_id.as_str()),
            Self::OpenNotesFolder => "notes-folder".to_owned(),
            Self::SwitchSource { source, to } => {
                let verb = match to {
                    SwitchTo::Pause => "pause",
                    SwitchTo::Resume => "resume",
                };
                format!("source:{verb}:{source}")
            }
            Self::OpenSourceSettings => "settings-sources".to_owned(),
            Self::TogglePauseAll => "pause-all".to_owned(),
            Self::OpenSettings => "settings".to_owned(),
            Self::OpenInspector => "inspector".to_owned(),
            Self::InstallUpdate => "install-update".to_owned(),
            Self::Quit => "quit".to_owned(),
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
    let mut entries = vec![
        MenuEntry::Status(status_line(&state.call)),
        MenuEntry::Separator,
        action("Open lifefs", TrayAction::OpenMain, Some("Cmd+O")),
        MenuEntry::Submenu {
            text: "Recent notes".to_owned(),
            entries: note_entries(&state.notes),
        },
        MenuEntry::Separator,
        MenuEntry::Submenu {
            text: "Sources".to_owned(),
            entries: source_entries(&state.sources, &state.paused_here),
        },
        action(state.pause.text(), TrayAction::TogglePauseAll, None),
        MenuEntry::Separator,
        action("Settings…", TrayAction::OpenSettings, Some("Cmd+,")),
        action("Inspector", TrayAction::OpenInspector, Some("Alt+Cmd+I")),
    ];
    match &state.update {
        UpdateOffer::NoneReady => {}
        UpdateOffer::Ready { version } => entries.push(MenuEntry::Action {
            text: format!("Install update {version} and restart"),
            action: TrayAction::InstallUpdate,
            accelerator: None,
        }),
    }
    entries.push(MenuEntry::Separator);
    entries.push(action("Quit lifefs", TrayAction::Quit, Some("Cmd+Q")));
    entries
}

/// The disabled first row: the live call with its start time in IST, or why there is none.
fn status_line(call: &Feed<CallNow>) -> String {
    match call {
        Feed::Loading => "Checking for a call…".to_owned(),
        Feed::Unreachable => "Server not reachable".to_owned(),
        Feed::Read(CallNow::Idle) => "No call right now".to_owned(),
        Feed::Read(CallNow::Live(live)) => {
            let phase = match live.phase {
                CallPhase::Detected => "Call detected",
                CallPhase::Recording => "● Recording",
                CallPhase::Paused => "Paused",
            };
            let title = live.title.as_deref().unwrap_or("Untitled call");
            let since = live
                .started_at
                .to_zoned(telemetry::timeline::ist())
                .strftime("%H:%M");
            format!(
                "{phase}: {} · since {since}",
                shorten(title, STATUS_TITLE_CHARS)
            )
        }
    }
}

fn note_entries(notes: &Feed<Vec<NoteRow>>) -> Vec<MenuEntry> {
    let mut entries = match notes {
        Feed::Loading => vec![MenuEntry::Status("Loading…".to_owned())],
        Feed::Unreachable => vec![MenuEntry::Status("Server not reachable".to_owned())],
        Feed::Read(rows) if rows.is_empty() => vec![MenuEntry::Status("No notes yet".to_owned())],
        Feed::Read(rows) => rows
            .iter()
            .map(|row| MenuEntry::Action {
                text: format!(
                    "{} · {}",
                    shorten(&row.title, NOTE_TITLE_CHARS),
                    progress_text(row.progress)
                ),
                action: TrayAction::OpenMeeting(row.meeting_id.clone()),
                accelerator: None,
            })
            .collect(),
    };
    entries.push(MenuEntry::Separator);
    entries.push(action(
        "Open notes folder",
        TrayAction::OpenNotesFolder,
        None,
    ));
    entries
}

const fn progress_text(progress: NoteProgress) -> &'static str {
    match progress {
        NoteProgress::Ready => "Note ready",
        NoteProgress::Writing => "Writing note",
        NoteProgress::TooShort => "Too short for a note",
        NoteProgress::SummaryFailed => "Summary failed",
        NoteProgress::NoteFailed => "Note failed",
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

fn source_entries(
    sources: &Feed<Vec<(SourceKind, SourceConnection)>>,
    paused_here: &BTreeSet<SourceKind>,
) -> Vec<MenuEntry> {
    // A pause on this Mac shows at once, before the server hears of it.
    let row = |source: SourceKind, server: Option<SourceConnection>| {
        let health = if paused_here.contains(&source) {
            SourceRowHealth::Paused
        } else {
            match server {
                None => SourceRowHealth::Unknown,
                Some(SourceConnection::Healthy) => SourceRowHealth::Healthy,
                Some(SourceConnection::Paused) => SourceRowHealth::Paused,
                Some(SourceConnection::NeedsAuth | SourceConnection::Degraded) => {
                    SourceRowHealth::NeedsAttention
                }
            }
        };
        source_entry(source, health)
    };
    let notice = match sources {
        Feed::Read(listed) if listed.is_empty() => {
            return vec![MenuEntry::Status("No sources are set up yet".to_owned())];
        }
        Feed::Read(listed) => {
            return listed
                .iter()
                .map(|(source, connection)| row(*source, Some(*connection)))
                .collect();
        }
        Feed::Loading => "Loading…",
        Feed::Unreachable => "Server not reachable",
    };
    // Without the server, the sources this Mac can pause still show and still switch.
    std::iter::once(MenuEntry::Status(notice.to_owned()))
        .chain(switchable().map(|source| row(source, None)))
        .collect()
}

fn source_entry(source: SourceKind, health: SourceRowHealth) -> MenuEntry {
    let suffix = match health {
        SourceRowHealth::Healthy | SourceRowHealth::Unknown => "",
        SourceRowHealth::Paused => " (Paused)",
        SourceRowHealth::NeedsAttention => " (Needs attention)",
    };
    let is_switchable = switchable().any(|candidate| candidate == source);
    let action = match (is_switchable, health) {
        (false, _) => TrayAction::OpenSourceSettings,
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
        text: format!("{}{suffix}", source_name(source)),
        is_checked: health == SourceRowHealth::Healthy,
        action,
    }
}

/// The same words the Settings window uses for each source.
const fn source_name(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Meet => "Meet extension",
        SourceKind::SlackHuddle => "Slack huddle captions",
        SourceKind::GoogleCalendar => "Google Calendar",
        SourceKind::McLegacy => "meeting-capture import",
        SourceKind::CallAudio => "Call audio",
    }
}

/// `text` cut to `max` characters, with an ellipsis when cut.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}
