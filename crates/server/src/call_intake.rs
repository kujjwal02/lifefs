//! What a Meet or huddle observation body says about its call. The source crates own the body
//! shapes; this maps each line kind to a [`CallLine`] for the store's call book.

use jiff::Timestamp;
use lifefs_core::{CallLine, CallSignal, ClosedSet, SourceEndReason, SourceKind};
use lifefs_source_meet::{CallEvent as MeetEvent, EndReason, clean_title};
use lifefs_source_slack_huddle::{Channel, HuddleLine, UNNAMED_HUDDLE_TITLE};
use lifefs_store::CallIntake;

use crate::store_port::NewObservation;

/// The call intake for a call source's observation, or `None` for a source without calls. A body
/// the source parser cannot read is still stored; it moves no call, and the parse job reports it.
#[must_use]
pub fn call_intake(observation: &NewObservation) -> Option<CallIntake> {
    match observation.source_kind {
        SourceKind::Meet => Some(meet_intake(observation)),
        SourceKind::SlackHuddle => Some(huddle_intake(observation)),
        SourceKind::GoogleCalendar | SourceKind::McLegacy => None,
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
        MeetEvent::CallStarted {
            meeting_code,
            title,
            ..
        } => CallLine::Opened {
            meeting_key: meeting_code,
            title: title.as_deref().and_then(clean_title),
        },
        // The call row takes the title the note shows. A title that is only the meeting code
        // names nothing, so it moves nothing.
        MeetEvent::Titled { title, .. } => {
            clean_title(&title).map_or(CallLine::Unrecognised, |title| CallLine::Titled { title })
        }
        MeetEvent::Caption { .. } => CallLine::Heard(CallSignal::Caption),
        MeetEvent::Chat { .. } => CallLine::Heard(CallSignal::Chat),
        MeetEvent::Roster { .. } => CallLine::Heard(CallSignal::Roster),
        MeetEvent::Health { .. } => CallLine::Heard(CallSignal::Health),
        MeetEvent::Heartbeat { .. } => CallLine::Heard(CallSignal::Heartbeat),
        MeetEvent::RecordingStopped { .. } => CallLine::PauseRequested,
        MeetEvent::RecordingResumed { .. } => CallLine::ResumeRequested,
        MeetEvent::CallEnded { reason, .. } => meet_end(reason),
        MeetEvent::Unknown => CallLine::Unrecognised,
    };
    CallIntake {
        line: call_line,
        at,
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
        // The huddle id is the stream key, so a huddle the reader resumed keeps its call.
        HuddleLine::Started { channel, .. } => CallLine::Opened {
            meeting_key: observation.stream_key.clone(),
            // A huddle that started while paused names no channel (decision 54).
            title: Some(match channel {
                Channel::Named(name) => name,
                Channel::Withheld => UNNAMED_HUDDLE_TITLE.to_owned(),
            }),
        },
        HuddleLine::Titled { channel, .. } => CallLine::Titled { title: channel },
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
        HuddleLine::Ended { .. } => CallLine::SourceEnded(SourceEndReason::WindowClosed),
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
