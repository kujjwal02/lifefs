//! The Recent calls submenu: the calls that ended while this app ran, each with its start, length
//! and how it went. A call joins the list when a server read no longer lists it as live; its
//! tally comes from the detector feed, which keeps the last ended calls (meeting-capture
//! `crates/app/src/tray.rs:623-630` and `call_status.rs:1020-1043` at 9ea7e3a). A row opens its
//! call's meeting in the main window once a server read lists one.

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_detectors::TraceKey;
use lifefs_settings::ServerZone;

use super::call_watch::{CallTally, ProblemHistory};
use super::{
    CallNow, CallWatch, MenuEntry, STATUS_TITLE_CHARS, TrayAction, TrayState, action, shorten, text,
};
use crate::main_view_ids::MeetingId;

/// The detector feed keeps this many ended calls, so a longer list would show calls it forgot.
const KEPT_CALLS: usize = 5;

/// A call that ended while this app ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedCallRow {
    call_id: String,
    source: SourceKind,
    title: Option<String>,
    started_at: Timestamp,
    traces: Vec<TraceKey>,
    watch: CallWatch,
    meeting: EndedCallMeeting,
}

/// Whether the server has made a meeting for an ended call. The server makes it once, when the
/// call ends, so a row never goes back to `NotMade`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EndedCallMeeting {
    NotMade,
    Made(MeetingId),
}

/// How an ended call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOutcome {
    Recorded,
    RecordedWithProblems,
    NoCaptions,
}

impl CallOutcome {
    /// A call-audio call has no captions, so a zero count says nothing about it. The row says
    /// "no captions", not "no transcript": call audio may still give the meeting a transcript.
    const fn of(source: SourceKind, tally: CallTally) -> Self {
        let has_captions = match source {
            SourceKind::Meet | SourceKind::SlackHuddle => true,
            SourceKind::CallAudio | SourceKind::GoogleCalendar | SourceKind::McLegacy => false,
        };
        match (has_captions, tally.caption_count, tally.problems) {
            (true, 0, _) => Self::NoCaptions,
            (_, _, ProblemHistory::NoneRaised) => Self::Recorded,
            (_, _, ProblemHistory::SomeRaised) => Self::RecordedWithProblems,
        }
    }
}

impl TrayState {
    /// Moves the calls the last answered read listed and `listed` does not into the ended list,
    /// newest first.
    pub(super) fn keep_ended_calls(&mut self, listed: &CallNow) {
        let ended: Vec<EndedCallRow> = self
            .last_listed
            .calls()
            .filter(|before| {
                !listed
                    .calls()
                    .any(|now| now.stop.call_id == before.stop.call_id)
            })
            .map(|before| EndedCallRow {
                call_id: before.stop.call_id.clone(),
                source: before.stop.source,
                title: before.title.clone(),
                started_at: before.started_at,
                traces: before.traces.clone(),
                watch: before.watch.clone(),
                meeting: EndedCallMeeting::NotMade,
            })
            .collect();
        if ended.is_empty() {
            return;
        }
        self.recent_calls
            .retain(|kept| !ended.iter().any(|row| row.call_id == kept.call_id));
        self.recent_calls.splice(0..0, ended);
        self.recent_calls.truncate(KEPT_CALLS);
    }

    /// Reads each ended call's watch again. A watch the feed no longer holds as ended keeps the
    /// last tally: the detectors forget an ended call once newer ones push it out.
    pub(super) fn show_ended_watches(&mut self, watch_of: impl Fn(&[TraceKey]) -> CallWatch) {
        for row in &mut self.recent_calls {
            match watch_of(&row.traces) {
                ended @ CallWatch::Ended(_) => row.watch = ended,
                CallWatch::Unwatched | CallWatch::Watched { .. } => {}
            }
        }
    }

    /// Whether an ended call still waits for the detectors to end its open trace. A row the
    /// detectors never opened gets no tally, so it is not waited for.
    pub(super) fn is_awaiting_tally(&self) -> bool {
        self.recent_calls.iter().any(|row| match row.watch {
            CallWatch::Watched { .. } => true,
            CallWatch::Unwatched | CallWatch::Ended(_) => false,
        })
    }

    /// Gives each ended call the meeting `meetings` lists for it, by call id. A call the list
    /// leaves out keeps the meeting it has, as the list holds only the server's newest calls.
    pub fn show_call_meetings(&mut self, meetings: &[(String, MeetingId)]) {
        for row in &mut self.recent_calls {
            if let Some((_, meeting_id)) =
                meetings.iter().find(|(call_id, _)| *call_id == row.call_id)
            {
                row.meeting = EndedCallMeeting::Made(meeting_id.clone());
            }
        }
    }
}

/// The Recent calls submenu, when an ended call has a tally. A call this Mac did not capture has
/// no detector trace, so it has no row. A row with no meeting yet stays disabled and says so, since
/// a call the server makes no meeting for, such as one stopped at once, never opens.
pub(super) fn recent_calls_entry(state: &TrayState) -> Option<MenuEntry> {
    let entries: Vec<MenuEntry> = state
        .recent_calls
        .iter()
        .filter_map(|row| match row.watch {
            CallWatch::Ended(tally) => {
                let words = summary(row, tally, &state.time_zone);
                Some(match &row.meeting {
                    EndedCallMeeting::NotMade => MenuEntry::Status(text::awaiting_meeting(&words)),
                    EndedCallMeeting::Made(meeting_id) => {
                        action(&words, TrayAction::OpenMeeting(meeting_id.clone()), None)
                    }
                })
            }
            CallWatch::Unwatched | CallWatch::Watched { .. } => None,
        })
        .collect();
    (!entries.is_empty()).then(|| MenuEntry::Submenu {
        text: text::RECENT_CALLS.to_owned(),
        entries,
    })
}

fn summary(row: &EndedCallRow, tally: CallTally, zone: &ServerZone) -> String {
    let title = row
        .title
        .as_deref()
        .map(|title| shorten(title, STATUS_TITLE_CHARS));
    let minutes = tally
        .ended_at
        .duration_since(row.started_at)
        .as_secs()
        .max(0)
        / 60;
    text::recent_call(&text::RecentCallWords {
        source: row.source,
        title: title.as_deref(),
        started: &zone.shown(row.started_at, "%d %b %H:%M"),
        minutes: minutes.unsigned_abs(),
        outcome: CallOutcome::of(row.source, tally),
    })
}
