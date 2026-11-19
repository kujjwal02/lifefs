//! What a whole call says about itself: its start, its last event and how long Meet refused
//! captions.

use jiff::{SignedDuration, Timestamp};

use crate::event::{CallEvent, MeetLine};

/// What a `call_started` event says about its call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallStart {
    /// Trimmed, without a `meet/` prefix. `None` when blank.
    pub meeting_code: Option<String>,
    /// The title as [`clean_title`] keeps it.
    pub title: Option<String>,
}

impl CallStart {
    /// The start `event` reports, if it is a `call_started`.
    #[must_use]
    pub fn from_event(event: &CallEvent) -> Option<Self> {
        match event {
            CallEvent::CallStarted {
                meeting_code,
                title,
                ..
            } => {
                // Meet extension 0.7.0 and older read `/meet/<code>` URLs as `meet/<code>`.
                let meeting_code = meeting_code.trim();
                let meeting_code = Some(meeting_code.strip_prefix("meet/").unwrap_or(meeting_code))
                    .filter(|code| !code.is_empty())
                    .map(str::to_owned);
                let title = title.as_deref().and_then(clean_title);
                Some(Self {
                    meeting_code,
                    title,
                })
            }
            CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => None,
        }
    }
}

/// Meet's title on one line, so it reads the same in a heading, a file name and the tray menu.
/// `None` when blank or when it holds a meeting code: Meet titles a call with no calendar event
/// with its code, which says nothing about the meeting. The code is found by its shape, not by
/// the call's code, so a `titled` line, which carries no code, is cleaned the same way, and a
/// tab that misread the code from an odd URL cannot let one through.
#[must_use]
pub fn clean_title(title: &str) -> Option<String> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let holds_code = title
        .split(|letter: char| !(letter.is_alphanumeric() || letter == '-'))
        .any(is_meeting_code);
    (!title.is_empty() && !holds_code).then_some(title)
}

/// Meet's code shape, `abc-defg-hij`.
fn is_meeting_code(word: &str) -> bool {
    let parts = word.split('-').collect::<Vec<_>>();
    parts.iter().map(|part| part.len()).eq([3, 4, 3])
        && parts
            .iter()
            .all(|part| part.chars().all(|letter| letter.is_ascii_lowercase()))
}

/// What a whole call says about its call.
#[derive(Debug, Clone)]
pub struct CallSummary {
    /// From the first `call_started`. A rejoined call has one per session, and the first names
    /// the call.
    pub start: Option<CallStart>,
    /// The first `call_started`'s time, else the earliest event time: a call whose
    /// `call_started` was lost still has times on its other events.
    pub started_at: Option<Timestamp>,
    pub last_at: Option<Timestamp>,
    /// Whether the last line ends the call.
    pub has_ended: bool,
    /// Whether the user's last stop or resume was a stop.
    pub is_recording_stopped: bool,
}

/// Summarises the lines of one call.
#[must_use]
pub fn summarize(lines: &[MeetLine]) -> CallSummary {
    let event_times = || lines.iter().filter_map(|line| line.event.at());
    let first_start = lines
        .iter()
        .find_map(|line| Some((line.event.at()?, CallStart::from_event(&line.event)?)));
    let started_at = first_start
        .as_ref()
        .map(|(at, _)| *at)
        .or_else(|| event_times().min());
    // A call that started or ran while paused has a `call_started` with no title (decision 54);
    // the title the tab sent when capture recorded names it. The last `titled` said wins, as it
    // does for the call row, so the note and the call list agree.
    let start = first_start.map(|(_, mut start)| {
        let last_titled = lines.iter().rev().find_map(|line| {
            let CallEvent::Titled { title, .. } = &line.event else {
                return None;
            };
            clean_title(title)
        });
        if last_titled.is_some() {
            start.title = last_titled;
        }
        start
    });
    CallSummary {
        start,
        started_at,
        last_at: event_times().max(),
        has_ended: lines.last().is_some_and(|line| line.event.ends_call()),
        is_recording_stopped: lines
            .iter()
            .rev()
            .find_map(|line| match line.event {
                CallEvent::RecordingStopped { .. } => Some(true),
                CallEvent::RecordingResumed { .. } => Some(false),
                CallEvent::CallStarted { .. }
                | CallEvent::Titled { .. }
                | CallEvent::Caption { .. }
                | CallEvent::Chat { .. }
                | CallEvent::Roster { .. }
                | CallEvent::Health { .. }
                | CallEvent::Heartbeat { .. }
                | CallEvent::CallEnded { .. }
                | CallEvent::Unknown => None,
            })
            .unwrap_or(false),
    }
}

/// The time Meet refused captions, and the caption events that still arrived in it. Meet can
/// report captions unavailable while its data channels keep sending them, so the refusal alone
/// does not mean the captions failed.
#[derive(Debug, Clone, Copy)]
pub struct CaptionRefusal {
    pub refused_for: SignedDuration,
    pub caption_event_count: usize,
}

/// Adds up each stretch from a health report with `captions_unavailable` to the next one
/// without it, or to the call's last event.
#[must_use]
pub fn caption_refusal(lines: &[MeetLine]) -> CaptionRefusal {
    let mut refused_for = SignedDuration::ZERO;
    let mut caption_event_count = 0;
    let mut refused_since: Option<Timestamp> = None;
    let mut last_at: Option<Timestamp> = None;
    for line in lines {
        let Some(at) = line.event.at() else {
            continue;
        };
        last_at = Some(last_at.map_or(at, |last_at| last_at.max(at)));
        match &line.event {
            CallEvent::Health {
                captions_unavailable,
                ..
            } => match (refused_since, *captions_unavailable) {
                (None, true) => refused_since = Some(at),
                (Some(since), false) => {
                    refused_for += at.duration_since(since).max(SignedDuration::ZERO);
                    refused_since = None;
                }
                (None, false) | (Some(_), true) => {}
            },
            CallEvent::Caption { .. } => {
                if refused_since.is_some() {
                    caption_event_count += 1;
                }
            }
            CallEvent::CallStarted { .. }
            | CallEvent::Titled { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => {}
        }
    }
    if let (Some(since), Some(last_at)) = (refused_since, last_at) {
        refused_for += last_at.duration_since(since).max(SignedDuration::ZERO);
    }
    CaptionRefusal {
        refused_for,
        caption_event_count,
    }
}
