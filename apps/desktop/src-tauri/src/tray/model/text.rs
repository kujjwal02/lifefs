//! Every word the menu bar menu shows, in one place, so the menu's language is read and changed
//! here. Titles from the server and counts are filled in by the functions below and in the two
//! submodules.

mod history_words;
mod setup_words;

pub use self::history_words::step_name;
pub(super) use self::history_words::{
    OPEN_NOTE, OVERWRITE_EDITS, OVERWRITE_FAILED, OVERWRITING, RECENT_CALLS, RETRY,
    RecentCallWords, awaiting_meeting, job_failed, job_waiting, overwrite_refused, recent_call,
};
pub(super) use self::setup_words::{
    EXTENSION_NEVER_SEEN, EXTENSION_PROTOCOL_DIFFERS, EXTENSION_SILENT,
    HUDDLE_ACCESSIBILITY_REFUSED, MEET_ACCESSIBILITY_REFUSED, MICROPHONE_REFUSED,
    SOURCE_SIGN_IN_AGAIN, SYSTEM_AUDIO_REFUSED, calendar_account, drive_archived,
    drive_not_archived, drive_on, drive_sign_in_again, drive_uploading,
};

use lifefs_core::SourceKind;

use jiff::{SignedDuration, Timestamp};
use lifefs_detectors::{Layer, Problem};

use super::call_watch::{CaptionNote, CaptionRow, CaptionTally};
use super::{AudioRow, CallPhase, NoteProgress, OwnServerShown, PauseLabel, ReadFailure};
use crate::outbox_drain::PauseCause;
use crate::server_host::StartRefusal;

/// The tooltip's first line, above the status rows.
pub(super) const TOOLTIP_HEADING: &str = "lifefs";
pub(super) const CHECKING_FOR_CALL: &str = "Checking for a call…";
pub(super) const NO_CALL: &str = "No call right now";
pub(super) const UNTITLED_CALL: &str = "Untitled call";
pub(super) const STOP_RECORDING: &str = "Stop recording";
pub(super) const RESUME_RECORDING: &str = "Resume recording";
/// A huddle row's name: the huddle reader keeps no channel name.
pub(super) const SLACK_HUDDLE: &str = "Slack huddle";
pub(super) const RECONNECT: &str = "Reconnect to server";
// Only huddle video needs Screen Recording; Meet tab video comes from the extension.
pub(super) const SCREEN_RECORDING_REFUSED: &str =
    "Screen Recording access is off: huddle video is not recorded";
pub(super) const OPEN_LIFEFS: &str = "Open lifefs";
pub(super) const RECENT_NOTES: &str = "Recent notes";
pub(super) const SOURCES: &str = "Sources";
pub(super) const SETTINGS: &str = "Settings…";
pub(super) const INSPECTOR: &str = "Inspector";
pub(super) const SHOW_LOG_FILE: &str = "Show log file";
pub(super) const UPDATES_OFF: &str = "Check for updates (release builds only)";
pub(super) const CHECK_FOR_UPDATES: &str = "Check for updates";
pub(super) const CHECKING_FOR_UPDATES: &str = "Checking for updates…";
pub(super) const INSTALLING_UPDATE: &str = "Installing update…";
pub(super) const QUIT: &str = "Quit lifefs";
pub(super) const LOADING: &str = "Loading…";
pub(super) const NO_NOTES: &str = "No notes yet";
pub(super) const OPEN_NOTES_FOLDER: &str = "Open notes folder";
pub(super) const NO_SOURCES: &str = "No sources are set up yet";
pub(super) const SOURCE_PAUSED: &str = " (Paused)";
pub(super) const SOURCE_NEEDS_ATTENTION: &str = " (Needs attention)";
pub(super) const HUDDLE_OUTBOX_UNREADABLE: &str =
    "Huddle captions are off: the outbox file cannot be read";
pub(super) const HUDDLE_DECLINED: &str =
    "Huddle not recorded: the Slack huddle source was paused when it started";
pub(super) const RETRY_ONE_UPLOAD: &str = "Retry rejected uploads (1)";

pub(super) const fn phase(phase: CallPhase) -> &'static str {
    match phase {
        CallPhase::Detected => "Call detected",
        CallPhase::Recording => "● Recording",
        CallPhase::Paused => "Paused",
    }
}

/// The first row for a live call: `<phase>: <title>`, with `(+N)` for more calls. The start time
/// has its own row, `live_since`, so the title row stays short and the menu stays narrow.
pub(super) fn live_status(phase: CallPhase, title: &str, others: usize) -> String {
    let more = match others {
        0 => String::new(),
        count => format!(" (+{count})"),
    };
    format!("{}: {title}{more}", self::phase(phase))
}

/// The second row for a live call: its start time, as `ServerZone::clock` writes it.
pub(super) fn live_since(since: &str) -> String {
    format!("Since {since}")
}

/// The audio row under a live call. `None` for a hidden row. `clock` writes a time with its zone.
pub(super) fn audio(row: AudioRow, clock: impl Fn(Timestamp) -> String) -> Option<String> {
    match row {
        AudioRow::Hidden => None,
        AudioRow::Starting => Some("Audio: starting".to_owned()),
        AudioRow::Recording => Some("Audio: recording".to_owned()),
        AudioRow::Restarting => Some("Audio: the recorder stopped, restarting".to_owned()),
        AudioRow::Down { since } => Some(format!(
            "Audio: down since {}, retrying every {} s",
            clock(since),
            lifefs_capture_supervisor::AUDIO_LATE_DELAY.as_secs()
        )),
        AudioRow::Asleep => Some("Audio: paused while the Mac sleeps".to_owned()),
    }
}

/// A row under a live call named for its call, when more than one call is live.
pub(super) fn row_of_call(title: &str, row: &str) -> String {
    format!("{title} · {row}")
}

/// The caption row under a live call. `clock` writes a time with its zone.
pub(super) fn captions(row: CaptionRow, clock: impl Fn(Timestamp) -> String) -> String {
    match row {
        CaptionRow::Waiting { since } => format!("Captions: waiting since {}", clock(since)),
        CaptionRow::Recording { tally, note } => {
            format!("Captions: {}{}", caption_tally(tally), caption_note(note))
        }
        // " · " parts the row as the other rows do; the problem keeps the detectors' words.
        CaptionRow::Problem { problem, tally } => {
            format!(
                "Captions: {} · {}",
                problem.caption_status(),
                caption_tally(tally)
            )
        }
        CaptionRow::StoppedByUser { tally } => {
            format!("Captions: stopped by you · {}", caption_tally(tally))
        }
    }
}

fn caption_tally(tally: CaptionTally) -> String {
    match tally {
        CaptionTally::NoneYet => "no captions yet".to_owned(),
        CaptionTally::Counted { count: 1, last_age } => {
            format!("1 caption, last {}", CaptionAge::of(last_age).text())
        }
        CaptionTally::Counted { count, last_age } => {
            format!("{count} captions, last {}", CaptionAge::of(last_age).text())
        }
    }
}

/// The last caption's age in coarse steps. The row's text changes only at a step, so a call with
/// steady captions redraws the row rarely instead of each second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionAge {
    /// Under 10 s.
    JustNow,
    /// 10 s to 30 s.
    TenSeconds,
    /// 30 s to 1 min.
    ThirtySeconds,
    /// Whole minutes, 1 to 59.
    Minutes(i64),
    /// Whole hours.
    Hours(i64),
}

impl CaptionAge {
    const fn of(age: SignedDuration) -> Self {
        match age.as_secs() {
            ..10 => Self::JustNow,
            10..30 => Self::TenSeconds,
            30..60 => Self::ThirtySeconds,
            seconds @ 60..3600 => Self::Minutes(seconds / 60),
            seconds => Self::Hours(seconds / 3600),
        }
    }

    fn text(self) -> String {
        match self {
            Self::JustNow => "just now".to_owned(),
            Self::TenSeconds => "10 s ago".to_owned(),
            Self::ThirtySeconds => "30 s ago".to_owned(),
            Self::Minutes(minutes) => format!("{minutes} min ago"),
            Self::Hours(hours) => format!("{hours} h ago"),
        }
    }
}

const fn caption_note(note: CaptionNote) -> &'static str {
    match note {
        CaptionNote::Unremarkable => "",
        CaptionNote::FromThePage => ", from the page",
        CaptionNote::PartlyRead => ", partly read",
        CaptionNote::UntestedSlackVersion => ", untested Slack version",
    }
}

/// A capture problem row, such as `Audio problem: your mic is lost, since 10:35 (UTC+05:30)`.
pub(super) fn capture_problem(problem: Problem, since: &str) -> String {
    let medium = match problem.layer() {
        Layer::Video => "Video",
        Layer::AudioHelper | Layer::AudioRemote | Layer::AudioMic => "Audio",
        // The snapshot lists capture layers only; the caption row names a caption problem.
        Layer::Extension
        | Layer::MeetPage
        | Layer::MeetCaptions
        | Layer::CaptionDecoder
        | Layer::HuddleReader
        | Layer::Captions => "Caption",
    };
    format!("{medium} problem: {}, since {since}", problem.describe())
}

pub(super) fn stop_recording_of(title: &str) -> String {
    format!("{STOP_RECORDING}: {title}")
}

pub(super) fn install_update(version: &str) -> String {
    format!("Install update {version} and restart")
}

pub(super) fn note_row(title: &str, progress: NoteProgress) -> String {
    format!("{title} · {}", self::progress(progress))
}

const fn progress(progress: NoteProgress) -> &'static str {
    match progress {
        NoteProgress::Ready => "Note ready",
        NoteProgress::Writing => "Writing note",
        NoteProgress::TooShort => "Too short for a note",
        NoteProgress::SummaryFailed => "Summary failed",
        NoteProgress::NoteFailed => "Note failed",
        NoteProgress::Cancelled => "Cancelled",
        NoteProgress::EditsBlockNote => "Not updated: you edited it",
    }
}

/// The same words the Settings window uses for each source. The menu never lists the
/// meeting-capture import, so its name is only the fallback a closed match needs.
pub(super) const fn source_name(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Meet => "Meet",
        SourceKind::SlackHuddle => "Slack huddle captions",
        SourceKind::GoogleCalendar => "Google Calendar",
        SourceKind::McLegacy => "meeting-capture import",
        SourceKind::CallAudio => "Call audio",
    }
}

pub(super) const fn pause_label(label: PauseLabel) -> &'static str {
    match label {
        PauseLabel::PauseAll => "Pause all sources",
        PauseLabel::PauseFailed => "Pause all sources (the last switch failed on this Mac)",
        PauseLabel::ResumeAll => "Resume all sources",
        PauseLabel::ResumeFailed => "Resume all sources (the last switch failed on this Mac)",
    }
}

/// Why a read failed, in words that say what to fix.
pub(super) const fn read_failure(failure: ReadFailure) -> &'static str {
    match failure {
        ReadFailure::ServerUnreachable => "Server unreachable",
        ReadFailure::ServerFailed => "Server error: see the inspector",
        ReadFailure::ServerReplyUnknown => "Server reply not understood: update lifefs",
        ReadFailure::ServerPartUnread => "The server could not read this: see its log",
        ReadFailure::NoToken => "No device token: write ~/.config/lifefs/device.token",
        ReadFailure::TokenFileExposed => "Device token file is readable by others: chmod 600 it",
        ReadFailure::TokenRefused => "The server refused this Mac's device token",
        ReadFailure::OutboxUnreadable => "Uploads off: the outbox could not be read",
    }
}

/// Why a server read failed, or, while the app's own server is not up, why it is not.
pub(super) fn failure_text(failure: ReadFailure, own_server: OwnServerShown) -> String {
    let own_server_text = match own_server {
        OwnServerShown::NotRun => None,
        // The app's own server writes the token files; a new start replaces a missing or
        // exposed one.
        OwnServerShown::Running => match failure {
            ReadFailure::NoToken => Some("No device token: quit and reopen lifefs".to_owned()),
            ReadFailure::TokenFileExposed => {
                Some("Others can read the token file: quit and reopen lifefs".to_owned())
            }
            ReadFailure::ServerUnreachable
            | ReadFailure::ServerFailed
            | ReadFailure::ServerReplyUnknown
            | ReadFailure::ServerPartUnread
            | ReadFailure::TokenRefused
            | ReadFailure::OutboxUnreadable => None,
        },
        OwnServerShown::Starting => Some("Starting the lifefs server…".to_owned()),
        OwnServerShown::Restarting => {
            Some("The lifefs server stopped: starting it again".to_owned())
        }
        OwnServerShown::Stopping => Some("Quitting lifefs…".to_owned()),
        OwnServerShown::Failed(refusal) => Some(start_refusal(refusal)),
    };
    match own_server_text {
        Some(text) if failure.is_server_side() => text,
        Some(_) | None => read_failure(failure).to_owned(),
    }
}

fn start_refusal(refusal: StartRefusal) -> String {
    match refusal {
        StartRefusal::PortTaken { port } => {
            format!("Another program uses port {port}. Quit it, then reopen lifefs")
        }
        StartRefusal::ServerMissing | StartRefusal::PgvectorMissing => {
            "A part of lifefs is missing: reinstall lifefs".to_owned()
        }
        StartRefusal::ConfigUnwritable => {
            "lifefs could not write its settings folder. Check disk space, then reopen lifefs"
                .to_owned()
        }
        StartRefusal::KeepsExiting => {
            "The lifefs server keeps stopping: see logs/server-stderr.log, then reopen lifefs"
                .to_owned()
        }
    }
}

pub(super) fn uploads_paused(cause: PauseCause, waiting_rows: u32) -> String {
    format!(
        "Uploads paused: {} · {}",
        pause_cause(cause),
        lines_waiting(waiting_rows)
    )
}

pub(super) fn uploads_retrying(waiting_rows: u32) -> String {
    format!("Uploads retrying · {}", lines_waiting(waiting_rows))
}

const fn pause_cause(cause: PauseCause) -> &'static str {
    match cause {
        PauseCause::NoToken => "no device token",
        PauseCause::TokenFileExposed => "others can read the token file",
        PauseCause::TokenRefused => "the server refused the token",
        PauseCause::NotLifefs => "the address is not a lifefs server",
    }
}

fn lines_waiting(rows: u32) -> String {
    match rows {
        1 => "1 line waiting".to_owned(),
        rows => format!("{rows} lines waiting"),
    }
}

pub(super) fn huddle_key_unreadable(path: &str) -> String {
    format!("Huddle captions are off: fix or remove {path}")
}

pub(super) fn retry_uploads(rows: u32) -> String {
    format!("Retry rejected uploads ({rows})")
}

/// The count goes last, as in Retry rejected uploads beside it, so the row starts with the
/// words the notices name: "Retry failed jobs".
pub(super) fn retry_failed(jobs: u32) -> String {
    format!("Retry failed jobs ({jobs})")
}

/// A call stopped on this Mac whose Stop the server has not recorded yet.
pub(super) fn stop_owed(title: &str) -> String {
    format!("Stopped: {title} · saved on this Mac, sent when the server answers")
}

/// A call stopped on this Mac whose Stop the server would not record.
pub(super) fn stop_refused(title: &str) -> String {
    format!("Stopped: {title} · the server refused the Stop; see the inspector")
}

pub(super) fn resume_recording_of(title: &str) -> String {
    format!("{RESUME_RECORDING}: {title}")
}

/// A call stopped here whose Stop the server recorded, while its source still holds it.
pub(super) fn stop_recorded(title: &str) -> String {
    format!("Stopped: {title}")
}

/// A call whose Resume the source did not take: the inspector names why.
pub(super) fn resume_failed(title: &str) -> String {
    format!("Stopped: {title} · Resume did not start; see the inspector")
}
