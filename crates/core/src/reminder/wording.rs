//! The words of a reminder, as mrec wrote them, for each recording state.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{RecordingState, ReminderStage};

/// A longer title is cut: the notification center shows far less.
const MAX_TITLE_CHARS: usize = 200;
const UNTITLED: &str = "Your calendar meeting";

/// The text of one notification. The body holds the event title: content, never logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReminderWording {
    pub heading: String,
    pub body: String,
}

/// The reminder's words, or `None` when an unpaused recording of this occurrence runs and no
/// reminder is shown.
#[must_use]
pub fn wording(
    event_title: &str,
    stage: ReminderStage,
    recording: RecordingState,
) -> Option<ReminderWording> {
    let shown: String = event_title
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    let title = if shown.trim().is_empty() {
        UNTITLED
    } else {
        shown.as_str()
    };
    let timing = match stage {
        ReminderStage::AtStart => format!("{title} is starting."),
        ReminderStage::FiveMinutesIn => format!("{title} started five minutes ago."),
    };
    let (heading, body) = match recording {
        RecordingState::Matching => return None,
        RecordingState::Idle => not_recorded(title, stage),
        RecordingState::PausedMatching => (
            "Meeting recording paused",
            format!(
                "{timing} Recording for this calendar meeting is paused. Open lifefs to resume it."
            ),
        ),
        RecordingState::ActiveUnconfirmed => (
            "Check meeting recording",
            format!(
                "{timing} lifefs is recording, but can't confirm it is this meeting. Open lifefs to check."
            ),
        ),
        RecordingState::PausedUnconfirmed => (
            "Check meeting recording",
            format!(
                "{timing} A recording is paused, and lifefs can't confirm it is this meeting. Open lifefs to check."
            ),
        ),
    };
    Some(ReminderWording {
        heading: heading.to_owned(),
        body,
    })
}

fn not_recorded(title: &str, stage: ReminderStage) -> (&'static str, String) {
    match stage {
        ReminderStage::AtStart => (
            "Meeting starting",
            format!("{title} is starting. It isn't being recorded. Open lifefs to record it."),
        ),
        ReminderStage::FiveMinutesIn => (
            "Meeting isn't being recorded",
            format!(
                "{title} started five minutes ago and isn't being recorded. Open lifefs to record it."
            ),
        ),
    }
}
