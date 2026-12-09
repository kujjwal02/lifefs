//! The words of the Recent calls rows and of each meeting's submenu.

use lifefs_core::{JobKind, SourceKind};

use super::super::note_rows::FailureCause;
use super::super::overwrite_rows::OverwriteRefusal;
use super::super::recent_calls::CallOutcome;

pub(in crate::tray::model) const RECENT_CALLS: &str = "Recent calls";
pub(in crate::tray::model) const OPEN_NOTE: &str = "Open note";
pub(in crate::tray::model) const RETRY: &str = "Retry";
pub(in crate::tray::model) const OVERWRITE_EDITS: &str = "Overwrite my edits…";
pub(in crate::tray::model) const OVERWRITING: &str = "Overwriting…";
pub(in crate::tray::model) const OVERWRITE_FAILED: &str =
    "Not overwritten: the server did not write the note";

/// The disabled row under a refused overwrite. The notice says what to do next.
pub(in crate::tray::model) const fn overwrite_refused(refusal: OverwriteRefusal) -> &'static str {
    match refusal {
        OverwriteRefusal::Busy => "Not overwritten: lifefs is still working on this note",
        OverwriteRefusal::NoteChanged => "Not overwritten: the note changed. Open it to check.",
        OverwriteRefusal::NoTranscript => "Not overwritten: the meeting has no transcript",
        OverwriteRefusal::NoNotesFolder => "Not overwritten: no notes folder is set",
        OverwriteRefusal::NeedsYou => "Not overwritten: a problem needs you first",
    }
}

/// What one Recent calls row says. `started` is a day and time with its zone.
pub(in crate::tray::model) struct RecentCallWords<'a> {
    pub source: SourceKind,
    pub title: Option<&'a str>,
    pub started: &'a str,
    pub minutes: u64,
    pub outcome: CallOutcome,
}

/// `Standup (Meet) · 09 Dec 10:30 UTC+05:30, 32 min · recorded`. The caption count stays off the
/// row: it keeps the submenu narrow, and a call-audio call has no captions to count.
pub(in crate::tray::model) fn recent_call(words: &RecentCallWords<'_>) -> String {
    let outcome = match words.outcome {
        CallOutcome::Recorded => "recorded",
        CallOutcome::RecordedWithProblems => "recorded with problems",
        CallOutcome::NoTranscript => "no transcript",
    };
    format!(
        "{} · {}, {} min · {outcome}",
        call_name(words.source, words.title),
        words.started,
        words.minutes
    )
}

/// A Recent calls row the server lists no meeting for yet, so it cannot open.
pub(in crate::tray::model) fn awaiting_meeting(row: &str) -> String {
    format!("{row} · no meeting yet")
}

/// "Standup (Meet)", or the kind alone for a call with no title. The brackets keep the kind
/// apart from a title.
fn call_name(source: SourceKind, title: Option<&str>) -> String {
    let kind = match source {
        SourceKind::Meet => "Meet",
        SourceKind::SlackHuddle => "Slack huddle",
        SourceKind::CallAudio | SourceKind::GoogleCalendar | SourceKind::McLegacy => "Call",
    };
    match title {
        Some(title) => format!("{title} ({kind})"),
        None => kind.to_owned(),
    }
}

/// `Summary failed: every retry failed`.
pub(in crate::tray::model) fn job_failed(step: JobKind, cause: FailureCause) -> String {
    let cause = match cause {
        FailureCause::RetriesSpent => "every retry failed",
        FailureCause::NeedsYou => "it needs you; see the inspector",
        FailureCause::NeedsFix => "a fault in lifefs; see the inspector",
        FailureCause::Unsorted => "see the inspector",
    };
    format!("{} failed: {cause}", step_name(step))
}

/// `Summary: next try at 10:35 UTC+05:30`. `clock` writes a time with its zone.
pub(in crate::tray::model) fn job_waiting(step: JobKind, clock: &str) -> String {
    format!("{}: next try at {clock}", step_name(step))
}

/// A job step in the words the menu and the notices show.
pub const fn step_name(step: JobKind) -> &'static str {
    match step {
        JobKind::Transcribe => "Transcript",
        JobKind::MatchCalendar => "Calendar match",
        JobKind::Extract => "Summary",
        JobKind::RenderNote => "Note",
        JobKind::EchoPass => "Echo check",
        JobKind::CaptionCheck => "Caption check",
    }
}
