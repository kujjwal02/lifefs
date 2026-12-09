//! The call rows at the top: the status line, the calls stopped here with Resume while their
//! source still holds them, Stop for each live call and for each capture session on this Mac
//! the server has not listed, and Reconnect when the server does not answer or the drainer waits
//! for the user.

use super::note_rows::FailedJobRow;
use super::{
    CallWatch, Feed, MenuEntry, OwnServerShown, STATUS_TITLE_CHARS, TrayAction, TrayState, action,
    shorten, text,
};
use crate::call_permissions::CallPermission;
use crate::call_stop::mac_sessions::{MacRecording, MacSession};
use crate::call_stop::owed_stops::{MenuStop, PressedIn};
use crate::call_stop::server_stop::ServerStop;
use crate::call_stop::{ResumePress, StopKey, StopPress, StopTarget};
use crate::server::FailedJob;
use crate::server_pace::CallPresence;
use crate::uploads::{UploadsNow, UploadsStatus};
use lifefs_core::SourceKind;
use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_capture_supervisor::CallAudioState;
use lifefs_detectors::TraceKey;
use lifefs_settings::ServerZone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallNow {
    Idle,
    /// The server's live calls in its order. `first` is the one the status line names.
    Live {
        first: Box<LiveCallRow>,
        others: Vec<LiveCallRow>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCallRow {
    pub phase: CallPhase,
    pub title: Option<String>,
    pub started_at: Timestamp,
    pub stop: StopTarget,
    pub audio: AudioRow,
    /// The call's traces in the detector feed: one for each call key this Mac captures.
    pub traces: Vec<TraceKey>,
    pub watch: CallWatch,
}

/// The audio row under a live call, from this Mac's capture of it (decision 71).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioRow {
    /// No capture here, or one whose phase row already says it: paused or ending.
    Hidden,
    Starting,
    Recording,
    Restarting,
    Down {
        since: Timestamp,
    },
    Asleep,
}

impl AudioRow {
    #[must_use]
    pub const fn of(state: Option<CallAudioState>) -> Self {
        match state {
            None | Some(CallAudioState::Paused | CallAudioState::Ending) => Self::Hidden,
            Some(CallAudioState::Starting) => Self::Starting,
            Some(CallAudioState::Recording) => Self::Recording,
            Some(CallAudioState::Restarting { .. }) => Self::Restarting,
            Some(CallAudioState::Down { since }) => Self::Down { since },
            Some(CallAudioState::Asleep) => Self::Asleep,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    Detected,
    Recording,
    Paused,
}

impl CallNow {
    /// `Idle` when `calls` is empty.
    #[must_use]
    pub fn of(calls: Vec<LiveCallRow>) -> Self {
        let mut calls = calls.into_iter();
        match calls.next() {
            None => Self::Idle,
            Some(first) => Self::Live {
                first: Box::new(first),
                others: calls.collect(),
            },
        }
    }

    /// The calls left without those a Stop in `stopped` names.
    #[must_use]
    fn without(&self, stopped: &BTreeMap<StopKey, MenuStop>) -> Self {
        Self::of(
            self.calls()
                .filter(|live| !stopped.keys().any(|key| key.names(&live.stop)))
                .cloned()
                .collect(),
        )
    }

    pub(super) fn calls(&self) -> impl Iterator<Item = &LiveCallRow> {
        let (first, others) = match self {
            Self::Idle => (None, [].as_slice()),
            Self::Live { first, others } => (Some(&**first), others.as_slice()),
        };
        first.into_iter().chain(others)
    }
}

impl TrayState {
    /// Shows a read of the live calls, without the calls this menu stopped. A failed read keeps
    /// the calls of the last answered read for Stop.
    pub fn show_calls(&mut self, read: Feed<CallNow>) {
        self.call = match read {
            Feed::Read(call) => {
                self.keep_ended_calls(&call);
                self.last_listed = call.clone();
                self.forget_settled_stops();
                let shown = call.without(&self.stopped_here);
                self.last_live = shown.clone();
                Feed::Read(shown)
            }
            Feed::Loading => Feed::Loading,
            Feed::Failed(failure) => Feed::Failed(failure),
        };
    }

    /// Hides the stopped call's rows now, before the server is read again, and shows where the
    /// server's record of the Stop stands. The rows come from the last answered read as the
    /// server gave it, so `last_listed` keeps the stopped calls that `forget_settled_stops` reads.
    pub fn show_stop(&mut self, stop: MenuStop) {
        self.stopped_here.insert(stop.key.clone(), stop);
        // The Mac sessions redraw only when they change, so a settled Stop is dropped here.
        self.forget_settled_stops();
        self.last_live = self.last_listed.without(&self.stopped_here);
        match &mut self.call {
            Feed::Read(shown) => *shown = self.last_live.clone(),
            Feed::Loading | Feed::Failed(_) => {}
        }
    }

    /// Drops a resumed Stop. Its call shows again from the next read of the live calls.
    pub fn forget_stop(&mut self, key: &StopKey) {
        self.stopped_here.remove(key);
    }

    /// A call is under way while the last answered read listed one, or while this Mac captures a
    /// session the server may not have heard of yet. A failed read keeps the last answer, so a
    /// server outage in a call keeps the in-call pace.
    #[must_use]
    pub fn call_presence(&self) -> CallPresence {
        match (&self.last_listed, self.mac_sessions.is_empty()) {
            (CallNow::Live { .. }, _) | (CallNow::Idle, false) => CallPresence::InCall,
            (CallNow::Idle, true) => CallPresence::NoCall,
        }
    }

    pub fn show_mac_sessions(&mut self, sessions: Vec<MacSession>) {
        self.mac_sessions = sessions;
        self.forget_settled_stops();
    }

    /// Drops each Stop the server no longer owes whose call neither this Mac nor the server holds:
    /// there is nothing left to resume, and its status row would stay until the app quits. A Mac
    /// session is listed until its end: a Meet session's end line or its drop from the capture's
    /// sessions, a huddle's end. So a source that passes through a state with no session (a huddle
    /// reader checking its permission, a silent Meet tab) keeps the Stop.
    fn forget_settled_stops(&mut self) {
        let (sessions, listed) = (&self.mac_sessions, &self.last_listed);
        self.stopped_here
            .retain(|key, stopped| match stopped.server {
                ServerStop::Owed { .. } => true,
                ServerStop::Recorded | ServerStop::Refused | ServerStop::Resumed => {
                    is_held_here(stopped, sessions)
                        || listed.calls().any(|live| key.names(&live.stop))
                }
            });
    }

    /// Shows the server's failed jobs: their count in Retry failed, and each one's failure and
    /// Retry in its meeting's submenu.
    pub fn show_failed_jobs(&mut self, failed: &[FailedJob]) {
        self.failed_jobs = failed.iter().map(FailedJobRow::of).collect();
    }
}

/// The disabled first rows: the live call and its start time in `time_zone`, or why there is
/// none. Then for each live call its caption row, its capture problem rows and its audio row,
/// named when more than one call is live. A refusal in `refusals_shown` has its own row below, so
/// the capture problem rows leave it out.
pub(super) fn status_entries(
    call: &Feed<CallNow>,
    own_server: OwnServerShown,
    time_zone: &ServerZone,
    refusals_shown: &[CallPermission],
) -> Vec<MenuEntry> {
    let rows = match call {
        Feed::Loading => vec![text::CHECKING_FOR_CALL.to_owned()],
        Feed::Failed(failure) => vec![text::failure_text(*failure, own_server)],
        Feed::Read(CallNow::Idle) => vec![text::NO_CALL.to_owned()],
        Feed::Read(CallNow::Live { first, others }) => {
            let mut rows = vec![
                text::live_status(
                    first.phase,
                    &shorten(title_of(first), STATUS_TITLE_CHARS),
                    others.len(),
                ),
                text::live_since(&time_zone.clock(first.started_at)),
            ];
            rows.extend(detail_rows(first, others, time_zone, refusals_shown));
            rows
        }
    };
    rows.into_iter().map(MenuEntry::Status).collect()
}

fn detail_rows<'a>(
    first: &'a LiveCallRow,
    others: &'a [LiveCallRow],
    time_zone: &'a ServerZone,
    refusals_shown: &'a [CallPermission],
) -> impl Iterator<Item = String> + 'a {
    let is_alone = others.is_empty();
    std::iter::once(first).chain(others).flat_map(move |live| {
        let clock = |at| time_zone.clock(at);
        let rows = live
            .watch
            .rows(refusals_shown, clock)
            .into_iter()
            .chain(text::audio(live.audio, clock));
        if is_alone {
            rows.collect::<Vec<_>>()
        } else {
            let title = shorten(title_of(live), STATUS_TITLE_CHARS);
            rows.map(|row| text::row_of_call(&title, &row)).collect()
        }
    })
}

/// For each call stopped here: a disabled row while the server owes or refused the Stop, or
/// while the source still holds the session, then Resume while it does. meeting-capture offered
/// Resume for as long as the stopped call lasted (`crates/app/src/tray.rs:228-247` at 9ea7e3a).
/// A Stop pressed before an app restart offers no Resume (decision 124). A recorded Stop of a
/// call that is gone needs no row.
pub(super) fn stopped_entries(state: &TrayState) -> Vec<MenuEntry> {
    let resumable: Vec<&MenuStop> = state
        .stopped_here
        .values()
        .filter(|stopped| match stopped.pressed_in {
            PressedIn::ThisRun => is_held_here(stopped, &state.mac_sessions),
            PressedIn::EarlierRun => false,
        })
        .collect();
    let is_named = resumable.len() > 1;
    let mut entries = Vec::new();
    for stopped in state.stopped_here.values() {
        let title = shorten(title_of_stop(stopped), STATUS_TITLE_CHARS);
        let is_resumable = resumable.contains(&stopped);
        let status = match (stopped.server, is_resumable) {
            (ServerStop::Owed { .. }, _) => Some(text::stop_owed(&title)),
            (ServerStop::Refused, _) => Some(text::stop_refused(&title)),
            (ServerStop::Recorded, true) => Some(text::stop_recorded(&title)),
            (ServerStop::Resumed, true) => Some(text::resume_failed(&title)),
            (ServerStop::Recorded | ServerStop::Resumed, false) => None,
        };
        entries.extend(status.map(MenuEntry::Status));
        if is_resumable {
            entries.push(MenuEntry::Action {
                text: if is_named {
                    text::resume_recording_of(&title)
                } else {
                    text::RESUME_RECORDING.to_owned()
                },
                action: TrayAction::ResumeCall(ResumePress {
                    stop: stopped.clone(),
                }),
                accelerator: None,
            });
        }
    }
    entries
}

/// Whether the source on this Mac still holds a session the Stop stopped.
fn is_held_here(stopped: &MenuStop, sessions: &[MacSession]) -> bool {
    sessions.iter().any(|session| {
        session.source == stopped.source && stopped.session_ids.contains(&session.session_id)
    })
}

fn title_of_stop(stopped: &MenuStop) -> &str {
    stopped
        .title
        .as_deref()
        .unwrap_or_else(|| untitled(stopped.source))
}

const fn untitled(source: SourceKind) -> &'static str {
    match source {
        SourceKind::SlackHuddle => text::SLACK_HUDDLE,
        SourceKind::Meet
        | SourceKind::GoogleCalendar
        | SourceKind::McLegacy
        | SourceKind::CallAudio => text::UNTITLED_CALL,
    }
}

/// Stop under each live call. While a server read fails, Stop for each call of the last
/// answered read, named, since the status row names no call then: the Mac stops them without
/// the server. Reconnect when a server read failed, or when the drainer waits for the user to
/// fix the token or the address.
pub(super) fn call_entries(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    let unlisted = unlisted_stops(state);
    match &state.call {
        Feed::Read(CallNow::Live { first, others }) if others.is_empty() && unlisted.is_empty() => {
            entries.push(action(text::STOP_RECORDING, stop_action(first), None));
        }
        Feed::Read(live @ CallNow::Live { .. }) => entries.extend(named_stops(live)),
        Feed::Failed(_) => entries.extend(named_stops(&state.last_live)),
        Feed::Loading | Feed::Read(CallNow::Idle) => {}
    }
    entries.extend(unlisted);
    let is_server_failing = matches!(state.call, Feed::Failed(failure) if failure.is_server_side());
    let is_drainer_paused = matches!(
        state.uploads,
        Feed::Read(UploadsStatus {
            now: UploadsNow::Paused { .. },
            ..
        })
    );
    if is_server_failing || is_drainer_paused {
        entries.push(action(text::RECONNECT, TrayAction::Reconnect, None));
    }
    entries
}

fn named_stops(calls: &CallNow) -> impl Iterator<Item = MenuEntry> {
    calls.calls().map(|live| MenuEntry::Action {
        text: text::stop_recording_of(&shorten(title_of(live), STATUS_TITLE_CHARS)),
        action: stop_action(live),
        accelerator: None,
    })
}

/// Stop for each capture session on this Mac that no call the menu lists or stopped holds:
/// a call that started while the server was down, or one it has not read yet (decision 118).
fn unlisted_stops(state: &TrayState) -> Vec<MenuEntry> {
    let listed = match &state.call {
        Feed::Read(call) => call,
        Feed::Loading | Feed::Failed(_) => &state.last_live,
    };
    state
        .mac_sessions
        .iter()
        .filter(|session| {
            session.recording == MacRecording::Recording
                && !listed
                    .calls()
                    .any(|live| live.stop.session_ids.contains(&session.session_id))
                && !state
                    .stopped_here
                    .values()
                    .any(|stopped| stopped.session_ids.contains(&session.session_id))
        })
        .map(|session| {
            let title = session
                .title
                .as_deref()
                .unwrap_or_else(|| untitled(session.source));
            MenuEntry::Action {
                text: text::stop_recording_of(&shorten(title, STATUS_TITLE_CHARS)),
                action: TrayAction::StopCall(StopPress {
                    key: StopKey::Session {
                        session_id: session.session_id.clone(),
                    },
                    source: session.source,
                    session_ids: vec![session.session_id.clone()],
                    title: session.title.clone(),
                }),
                accelerator: None,
            }
        })
        .collect()
}

fn stop_action(live: &LiveCallRow) -> TrayAction {
    TrayAction::StopCall(StopPress::of_call(&live.stop, live.title.clone()))
}

fn title_of(live: &LiveCallRow) -> &str {
    live.title.as_deref().unwrap_or(text::UNTITLED_CALL)
}
