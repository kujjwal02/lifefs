//! Every word the menu bar menu shows, in one place, so the menu's language is read and changed
//! here. Titles from the server and counts are filled in by the functions below and in the two
//! submodules.

mod history_words;
mod setup_words;

pub(super) use self::history_words::{
    OPEN_NOTE, RECENT_CALLS, RETRY, RecentCallWords, job_failed, job_waiting, recent_call,
};
pub(super) use self::setup_words::{
    ACCESSIBILITY_REFUSED, EXTENSION_CONNECTED, EXTENSION_NEVER_SEEN, EXTENSION_PROTOCOL_DIFFERS,
    EXTENSION_SILENT, MICROPHONE_REFUSED, SOURCE_SIGN_IN_AGAIN, SYSTEM_AUDIO_REFUSED,
    calendar_account, drive_archived, drive_not_archived, drive_on, drive_sign_in_again,
    drive_uploading,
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
pub(super) const SCREEN_RECORDING_REFUSED: &str =
    "Screen Recording is off: calls record audio only";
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
    "Huddle capture is off: the outbox file cannot be read";
pub(super) const HUDDLE_DECLINED: &str =
    "Huddle not recorded: Slack huddles was paused when it started";
pub(super) const RETRY_ONE_UPLOAD: &str = "Retry 1 rejected upload";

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
        CaptionRow::Problem { problem, tally } => format!(
            "Captions: problem, {}; {}",
            problem_words(problem),
            caption_tally(tally)
        ),
        CaptionRow::StoppedByUser { tally } => {
            format!("Captions: stopped by you; {}", caption_tally(tally))
        }
    }
}

fn caption_tally(tally: CaptionTally) -> String {
    match tally {
        CaptionTally::NoneYet => "no captions yet".to_owned(),
        CaptionTally::Counted { count: 1, last_age } => {
            format!("1 caption, last {} ago", short_age(last_age))
        }
        CaptionTally::Counted { count, last_age } => {
            format!("{count} captions, last {} ago", short_age(last_age))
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

/// `5 s`, `3 min` or `2 h`: the row is redrawn every second, so seconds are exact enough.
fn short_age(age: SignedDuration) -> String {
    match age.as_secs() {
        seconds @ ..60 => format!("{seconds} s"),
        seconds @ 60..3600 => format!("{} min", seconds / 60),
        seconds => format!("{} h", seconds / 3600),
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
    format!(
        "{medium} problem: {}, since {since}",
        problem_words(problem)
    )
}

/// What a detector's problem means, in the user's words.
const fn problem_words(problem: Problem) -> &'static str {
    match problem {
        Problem::MeetCaptionsOff | Problem::HuddleCaptionsOff => "captions are off",
        Problem::MeetCaptionsUnavailable => "Meet captions unavailable (Google)",
        Problem::CaptionParseFailures => "captions arrive but cannot be read",
        Problem::CaptionsSilent => "no caption for 2 min while captions are on",
        Problem::NoCaptions => "no caption for 2 min",
        Problem::ExtensionDisconnected => "the Meet extension disconnected",
        Problem::MeetPageAway => "the Meet tab closed or reloaded",
        Problem::HuddleCaptionsUnreadable => "the huddle window cannot be read",
        Problem::MicPermissionRefused => "the Microphone permission is off",
        Problem::MicLost => "your mic is lost",
        Problem::MicDigitalSilence => "your mic records only silence",
        Problem::AudioCapturePermissionRefused => "the System Audio Recording permission is off",
        Problem::RemoteLost => "the call's sound is lost",
        Problem::RemoteDigitalSilence => "the call's sound records only silence",
        Problem::AudioHelperDown => "the audio recorder stopped",
        Problem::AudioNotResumed => "audio did not restart after sleep",
        Problem::ScreenRecordingRefused => "the Screen Recording permission is off",
        Problem::VideoHelperDown => "the video recorder stopped",
        Problem::VideoStreamLost => "the window video stopped",
    }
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
    }
}

/// The same words the Settings window uses for each source. The menu never lists the
/// meeting-capture import, so its name is only the fallback a closed match needs.
pub(super) const fn source_name(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Meet => "Meet extension",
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
    format!("Huddle capture is off: fix or remove {path}")
}

pub(super) fn retry_uploads(rows: u32) -> String {
    format!("Retry {rows} rejected uploads")
}

pub(super) fn retry_failed(jobs: u32) -> String {
    format!("Retry failed ({jobs})")
}

/// A call stopped on this Mac whose Stop the server has not recorded yet.
pub(super) fn stop_owed(title: &str) -> String {
    format!("Stopped: {title} · the server gets the Stop when it answers")
}

/// A call stopped on this Mac whose Stop the server would not record.
pub(super) fn stop_refused(title: &str) -> String {
    format!("Stopped: {title} · the server did not record the Stop")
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
