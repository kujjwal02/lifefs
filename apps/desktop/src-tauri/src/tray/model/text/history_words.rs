//! The words of the Recent calls rows and of each meeting's submenu.

use lifefs_core::{JobKind, SourceKind};

use super::super::note_rows::FailureCause;
use super::super::recent_calls::CallOutcome;

pub(in crate::tray::model) const RECENT_CALLS: &str = "Recent calls";
pub(in crate::tray::model) const OPEN_NOTE: &str = "Open note";
pub(in crate::tray::model) const RETRY: &str = "Retry";
pub(in crate::tray::model) const OVERWRITE_EDITS: &str = "Overwrite my edits";

/// What one Recent calls row says. `started` is a day and time, `ended` a clock with its zone.
pub(in crate::tray::model) struct RecentCallWords<'a> {
    pub source: SourceKind,
    pub title: Option<&'a str>,
    pub started: &'a str,
    pub ended: &'a str,
    pub caption_count: u64,
    pub minutes: u64,
    pub outcome: CallOutcome,
}

/// `09 Dec 10:30 to 11:02 UTC+05:30 · Meet Standup: 120 captions in 32 min, recorded`.
pub(in crate::tray::model) fn recent_call(words: &RecentCallWords<'_>) -> String {
    let outcome = match words.outcome {
        CallOutcome::Recorded => "recorded",
        CallOutcome::RecordedWithProblems => "recorded with problems",
        CallOutcome::NoTranscript => "no transcript",
    };
    let captions = match words.caption_count {
        1 => "1 caption".to_owned(),
        count => format!("{count} captions"),
    };
    format!(
        "{} to {} · {}: {captions} in {} min, {outcome}",
        words.started,
        words.ended,
        call_name(words.source, words.title),
        words.minutes
    )
}

/// "Meet <title>" or "Slack huddle <channel>".
fn call_name(source: SourceKind, title: Option<&str>) -> String {
    let kind = match source {
        SourceKind::Meet => "Meet",
        SourceKind::SlackHuddle => "Slack huddle",
        SourceKind::CallAudio | SourceKind::GoogleCalendar | SourceKind::McLegacy => "Call",
    };
    match title {
        Some(title) => format!("{kind} {title}"),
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

const fn step_name(step: JobKind) -> &'static str {
    match step {
        JobKind::Transcribe => "Transcript",
        JobKind::MatchCalendar => "Calendar match",
        JobKind::Extract => "Summary",
        JobKind::RenderNote => "Note",
        JobKind::EchoPass => "Echo check",
        JobKind::CaptionCheck => "Caption check",
    }
}
