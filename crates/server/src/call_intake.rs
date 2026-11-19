//! What a Meet or huddle observation body says about its call. The source crates own the body
//! shapes; this maps each line kind to a [`CallLine`] for the store's call book.

use jiff::Timestamp;
use lifefs_core::{CallLine, CallSignal, ClosedSet, SourceEndReason, SourceKind};
use lifefs_source_meet::{CallEvent as MeetEvent, EndReason, clean_title};
use lifefs_source_slack_huddle::{Channel, HuddleEndCause, HuddleLine, UNNAMED_HUDDLE_TITLE};
use lifefs_store::CallIntake;

use crate::store_port::NewObservation;

/// A call line and whether it carries the meeting's content.
pub struct IntakeLine {
    pub intake: CallIntake,
    pub content: LineContent,
}

/// What a pause holds back (decision 54): captions, chat, speech, names and titles. A body the
/// parser cannot read may carry any of them, so it counts as content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineContent {
    Content,
    NoContent,
}

/// The call intake for a call source's observation, or `None` for a source without calls. Call
/// audio never opens or moves a call; its lines join a call by call key. A body
/// the source parser cannot read is still stored; it moves no call, and the parse job reports it.
#[must_use]
pub fn call_intake(observation: &NewObservation) -> Option<IntakeLine> {
    match observation.source_kind {
        SourceKind::Meet => Some(meet_intake(observation)),
        SourceKind::SlackHuddle => Some(huddle_intake(observation)),
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
    }
}

fn meet_intake(observation: &NewObservation) -> IntakeLine {
    let Ok(lines) = lifefs_source_meet::read_lines(&[&observation.raw]) else {
        log_unreadable(observation.source_kind);
        return unrecognised(observation.observed_at);
    };
    let Some(line) = lines.into_iter().next() else {
        return unrecognised(observation.observed_at);
    };
    let at = line.event.at().unwrap_or(observation.observed_at);
    let (call_line, content) = match line.event {
        MeetEvent::CallStarted {
            meeting_code,
            title,
            ..
        } => {
            // The host strips the title while paused; a start that still has one names people.
            let content = if title.is_some() {
                LineContent::Content
            } else {
                LineContent::NoContent
            };
            (
                CallLine::Opened {
                    meeting_key: meeting_code,
                    title: title.as_deref().and_then(clean_title),
                },
                content,
            )
        }
        // The call row takes the title the note shows. A title that is only the meeting code
        // names nothing, so it moves nothing.
        MeetEvent::Titled { title, .. } => (
            clean_title(&title).map_or(CallLine::Unrecognised, |title| CallLine::Titled { title }),
            LineContent::Content,
        ),
        MeetEvent::Caption { .. } => (CallLine::Heard(CallSignal::Caption), LineContent::Content),
        MeetEvent::Chat { .. } => (CallLine::Heard(CallSignal::Chat), LineContent::Content),
        MeetEvent::Roster { .. } => (CallLine::Heard(CallSignal::Roster), LineContent::Content),
        MeetEvent::Health { .. } => (CallLine::Heard(CallSignal::Health), LineContent::NoContent),
        MeetEvent::Heartbeat { .. } => (
            CallLine::Heard(CallSignal::Heartbeat),
            LineContent::NoContent,
        ),
        MeetEvent::RecordingStopped { .. } => (CallLine::PauseRequested, LineContent::NoContent),
        MeetEvent::RecordingResumed { .. } => (CallLine::ResumeRequested, LineContent::NoContent),
        MeetEvent::CallEnded { reason, .. } => (meet_end(reason), LineContent::NoContent),
        MeetEvent::Unknown => (CallLine::Unrecognised, LineContent::Content),
    };
    IntakeLine {
        intake: CallIntake {
            line: call_line,
            at,
        },
        content,
    }
}

/// `idle` and `app_restarted` are ends meeting-capture's app wrote. In lifefs the server decides
/// those, so a line claiming one moves nothing.
fn meet_end(reason: EndReason) -> CallLine {
    match reason {
        EndReason::Left => CallLine::SourceEnded(SourceEndReason::Left),
        EndReason::TabClosed => CallLine::SourceEnded(SourceEndReason::TabClosed),
        EndReason::Kicked => CallLine::SourceEnded(SourceEndReason::Kicked),
        EndReason::PageUnload => CallLine::SourceEnded(SourceEndReason::PageUnload),
        // Popup Stop not resumed within 5 min: the same end as the tray's Stop.
        EndReason::Stopped => CallLine::UserStopped,
        EndReason::Idle | EndReason::AppRestarted => CallLine::Unrecognised,
    }
}

fn huddle_intake(observation: &NewObservation) -> IntakeLine {
    let Ok(lines) = lifefs_source_slack_huddle::read_lines(&[&observation.raw]) else {
        log_unreadable(observation.source_kind);
        return unrecognised(observation.observed_at);
    };
    let Some(line) = lines.into_iter().next() else {
        return unrecognised(observation.observed_at);
    };
    let at = line.seen_at();
    let (call_line, content) = match line {
        // The huddle id is the stream key, so a huddle the reader resumed keeps its call.
        HuddleLine::Started { channel, .. } => {
            // A huddle that started while paused names no channel (decision 54).
            let (title, content) = match channel {
                Channel::Named(name) => (name, LineContent::Content),
                Channel::Withheld => (UNNAMED_HUDDLE_TITLE.to_owned(), LineContent::NoContent),
            };
            (
                CallLine::Opened {
                    meeting_key: observation.stream_key.clone(),
                    title: Some(title),
                },
                content,
            )
        }
        HuddleLine::Titled { channel, .. } => {
            (CallLine::Titled { title: channel }, LineContent::Content)
        }
        HuddleLine::Row { .. } | HuddleLine::Overlay { .. } => {
            (CallLine::Heard(CallSignal::Caption), LineContent::Content)
        }
        HuddleLine::Tile { .. } | HuddleLine::TileGone { .. } => {
            (CallLine::Heard(CallSignal::Roster), LineContent::Content)
        }
        HuddleLine::Health { .. }
        | HuddleLine::Language { .. }
        | HuddleLine::LayoutProfile { .. }
        | HuddleLine::CaptionsTabPressed { .. } => {
            (CallLine::Heard(CallSignal::Health), LineContent::NoContent)
        }
        HuddleLine::RecordingStopped { .. } => (CallLine::PauseRequested, LineContent::NoContent),
        HuddleLine::RecordingResumed { .. } => (CallLine::ResumeRequested, LineContent::NoContent),
        HuddleLine::Heartbeat { .. } => (
            CallLine::Heard(CallSignal::Heartbeat),
            LineContent::NoContent,
        ),
        // Decision 55: only a closed window is the person leaving; a lost huddle is a drop.
        HuddleLine::Ended { cause, .. } => (
            CallLine::SourceEnded(match cause {
                HuddleEndCause::WindowClosed => SourceEndReason::WindowClosed,
                HuddleEndCause::Lost => SourceEndReason::PageUnload,
            }),
            LineContent::NoContent,
        ),
    };
    IntakeLine {
        intake: CallIntake {
            line: call_line,
            at,
        },
        content,
    }
}

const fn unrecognised(at: Timestamp) -> IntakeLine {
    IntakeLine {
        intake: CallIntake {
            line: CallLine::Unrecognised,
            at,
        },
        content: LineContent::Content,
    }
}

fn log_unreadable(source: SourceKind) {
    tracing::warn!(
        source.kind = source.as_str(),
        error.kind = "call_line_unreadable",
        "stored a call observation the source parser cannot read; it moves no call"
    );
}
