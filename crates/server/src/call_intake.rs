//! What a Meet or huddle observation body says about its call. The source crates own the body
//! shapes; this maps each line kind to a [`CallLine`] for the store's call book.

use jiff::Timestamp;
use lifefs_core::{CallLine, CallSignal, ClosedSet, SourceEndReason, SourceKind};
use lifefs_source_meet::{CallEvent as MeetEvent, EndReason, MeetEnd, clean_title};
use lifefs_source_slack_huddle::{Channel, HuddleEndCause, HuddleLine, UNNAMED_HUDDLE_TITLE};
use lifefs_store::CallIntake;

use crate::store_port::NewObservation;

/// The call intake for a call source's observation, or `None` for a source without calls. Call
/// audio never opens or moves a call; its lines join a call by call key. A body
/// the source parser cannot read is still stored; it moves no call, and the parse job reports it.
#[must_use]
pub fn call_intake(observation: &NewObservation) -> Option<CallIntake> {
    match observation.source_kind {
        SourceKind::Meet => Some(meet_intake(observation)),
        SourceKind::SlackHuddle => Some(huddle_intake(observation)),
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => None,
    }
}

fn meet_intake(observation: &NewObservation) -> CallIntake {
    let Ok(lines) = lifefs_source_meet::read_lines(&[&observation.raw]) else {
        log_unreadable(observation.source_kind);
        return unrecognised(observation.observed_at);
    };
    let Some(line) = lines.into_iter().next() else {
        return unrecognised(observation.observed_at);
    };
    let at = line.event.at().unwrap_or(observation.observed_at);
    let call_line = match line.event {
        // A title that holds the call's own code names nothing, so the call gets none.
        MeetEvent::CallStarted {
            meeting_code,
            title,
            ..
        } => CallLine::Opened {
            title: title
                .as_deref()
                .and_then(|title| clean_title(title, Some(&meeting_code))),
            meeting_key: meeting_code,
        },
        MeetEvent::Caption { .. } => CallLine::Heard(CallSignal::Caption),
        MeetEvent::Chat { .. } => CallLine::Heard(CallSignal::Chat),
        MeetEvent::Roster { .. } => CallLine::Heard(CallSignal::Roster),
        MeetEvent::Health { .. } => CallLine::Heard(CallSignal::Health),
        MeetEvent::Heartbeat { .. } => CallLine::Heard(CallSignal::Heartbeat),
        MeetEvent::RecordingStopped { .. } => CallLine::PauseRequested,
        MeetEvent::RecordingResumed { .. } => CallLine::ResumeRequested,
        MeetEvent::CallEnded { reason, .. } => meet_end(reason),
        // A stored line from a build before decision 72. It names a call that has no title
        // yet. The line does not carry the call's code, so only a blank title names nothing.
        MeetEvent::Titled { title, .. } => clean_title(&title, None)
            .map_or(CallLine::Unrecognised, |title| CallLine::Titled { title }),
        MeetEvent::Unknown => CallLine::Unrecognised,
    };
    CallIntake {
        line: call_line,
        at,
    }
}

fn meet_end(reason: EndReason) -> CallLine {
    match reason.end() {
        MeetEnd::Source(source_end) => CallLine::SourceEnded(source_end),
        MeetEnd::UserStopped => CallLine::UserStopped,
        MeetEnd::LeftToServer => CallLine::Unrecognised,
    }
}

fn huddle_intake(observation: &NewObservation) -> CallIntake {
    let Ok(lines) = lifefs_source_slack_huddle::read_lines(&[&observation.raw]) else {
        log_unreadable(observation.source_kind);
        return unrecognised(observation.observed_at);
    };
    let Some(line) = lines.into_iter().next() else {
        return unrecognised(observation.observed_at);
    };
    let at = line.seen_at();
    let call_line = match line {
        // The huddle id is the stream key, so a huddle the reader resumed keeps its call. A
        // stored start may name no channel; the call then has the source's neutral title.
        HuddleLine::Started { channel, .. } => CallLine::Opened {
            meeting_key: observation.stream_key.clone(),
            title: Some(match channel {
                Channel::Named(name) => name,
                Channel::Unnamed => UNNAMED_HUDDLE_TITLE.to_owned(),
            }),
        },
        HuddleLine::Row { .. } | HuddleLine::Overlay { .. } => CallLine::Heard(CallSignal::Caption),
        HuddleLine::Tile { .. } | HuddleLine::TileGone { .. } => {
            CallLine::Heard(CallSignal::Roster)
        }
        HuddleLine::Health { .. }
        | HuddleLine::Language { .. }
        | HuddleLine::LayoutProfile { .. }
        | HuddleLine::CaptionsTabPressed { .. } => CallLine::Heard(CallSignal::Health),
        HuddleLine::RecordingStopped { .. } => CallLine::PauseRequested,
        HuddleLine::RecordingResumed { .. } => CallLine::ResumeRequested,
        HuddleLine::Heartbeat { .. } => CallLine::Heard(CallSignal::Heartbeat),
        // A stored line from a build before decision 72; see the Meet arm.
        HuddleLine::Titled { channel, .. } => {
            let channel = channel.trim();
            if channel.is_empty() {
                CallLine::Unrecognised
            } else {
                CallLine::Titled {
                    title: channel.to_owned(),
                }
            }
        }
        // Decision 55: only a closed window is the person leaving; a lost huddle is a drop.
        HuddleLine::Ended { cause, .. } => CallLine::SourceEnded(match cause {
            HuddleEndCause::WindowClosed => SourceEndReason::WindowClosed,
            HuddleEndCause::Lost => SourceEndReason::PageUnload,
        }),
    };
    CallIntake {
        line: call_line,
        at,
    }
}

const fn unrecognised(at: Timestamp) -> CallIntake {
    CallIntake {
        line: CallLine::Unrecognised,
        at,
    }
}

fn log_unreadable(source: SourceKind) {
    tracing::warn!(
        source.kind = source.as_str(),
        error.kind = "call_line_unreadable",
        "stored a call observation the source parser cannot read; it moves no call"
    );
}
