//! The call rows at the top: the status line, the calls stopped here that the server has not
//! recorded, Stop for each live call, and Reconnect when the server does not answer or the
//! drainer waits for the user.

use super::{
    Feed, MenuEntry, OwnServerShown, STATUS_TITLE_CHARS, TrayAction, TrayState, action, shorten,
    text,
};
use crate::call_stop::StopTarget;
use crate::call_stop::server_stop::ServerStop;
use crate::uploads::{UploadsNow, UploadsStatus};
use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_capture_supervisor::CallAudioState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallNow {
    Idle,
    /// The server's live calls in its order. `first` is the one the status line names.
    Live {
        first: LiveCallRow,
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
                first,
                others: calls.collect(),
            },
        }
    }

    /// The calls left without `stopped`.
    #[must_use]
    fn without(&self, stopped: &BTreeMap<String, StoppedCall>) -> Self {
        Self::of(
            self.calls()
                .filter(|live| !stopped.contains_key(&live.stop.call_id))
                .cloned()
                .collect(),
        )
    }

    fn calls(&self) -> impl Iterator<Item = &LiveCallRow> {
        let (first, others) = match self {
            Self::Idle => (None, [].as_slice()),
            Self::Live { first, others } => (Some(first), others.as_slice()),
        };
        first.into_iter().chain(others)
    }
}

/// A call stopped from this menu, and the server's record of the Stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoppedCall {
    title: Option<String>,
    server: ServerStop,
}

impl TrayState {
    /// Shows a read of the live calls, without the calls this menu stopped. A failed read keeps
    /// the calls of the last answered read for Stop.
    pub fn show_calls(&mut self, read: Feed<CallNow>) {
        self.call = match read {
            Feed::Read(call) => {
                let shown = call.without(&self.stopped_here);
                self.last_live = shown.clone();
                Feed::Read(shown)
            }
            Feed::Loading => Feed::Loading,
            Feed::Failed(failure) => Feed::Failed(failure),
        };
    }

    /// Hides `call_id`'s rows now, before the server is read again, and shows where the
    /// server's record of the Stop stands.
    pub fn show_stop(&mut self, call_id: String, title: Option<String>, server: ServerStop) {
        self.stopped_here
            .insert(call_id, StoppedCall { title, server });
        self.last_live = self.last_live.without(&self.stopped_here);
        let shown = std::mem::replace(&mut self.call, Feed::Loading);
        self.show_calls(shown);
    }

    pub const fn show_failed_jobs(&mut self, count: u32) {
        self.failed_jobs = count;
    }
}

/// The disabled first rows: the live call and its start time in IST, or why there is none.
/// Then an audio row for each live call this Mac captures, named when more than one is live.
pub(super) fn status_entries(call: &Feed<CallNow>, own_server: OwnServerShown) -> Vec<MenuEntry> {
    let rows = match call {
        Feed::Loading => vec![text::CHECKING_FOR_CALL.to_owned()],
        Feed::Failed(failure) => vec![text::failure_text(*failure, own_server)],
        Feed::Read(CallNow::Idle) => vec![text::NO_CALL.to_owned()],
        Feed::Read(CallNow::Live { first, others }) => {
            let since = first
                .started_at
                .to_zoned(telemetry::timeline::ist())
                .strftime("%H:%M")
                .to_string();
            let mut rows = vec![
                text::live_status(
                    first.phase,
                    &shorten(title_of(first), STATUS_TITLE_CHARS),
                    others.len(),
                ),
                text::live_since(&since),
            ];
            rows.extend(audio_rows(first, others));
            rows
        }
    };
    rows.into_iter().map(MenuEntry::Status).collect()
}

fn audio_rows<'a>(
    first: &'a LiveCallRow,
    others: &'a [LiveCallRow],
) -> impl Iterator<Item = String> + 'a {
    let is_alone = others.is_empty();
    std::iter::once(first)
        .chain(others)
        .filter_map(move |live| {
            let audio = text::audio(live.audio, |since| {
                since
                    .to_zoned(telemetry::timeline::ist())
                    .strftime("%H:%M")
                    .to_string()
            })?;
            Some(if is_alone {
                audio
            } else {
                text::audio_of_call(&shorten(title_of(live), STATUS_TITLE_CHARS), &audio)
            })
        })
}

/// A disabled row for each call stopped here whose Stop the server has not recorded, or would
/// not record. A recorded Stop needs no row: the call is over.
pub(super) fn stopped_entries(state: &TrayState) -> Vec<MenuEntry> {
    state
        .stopped_here
        .values()
        .filter_map(|stopped| {
            let title = shorten(
                stopped.title.as_deref().unwrap_or(text::UNTITLED_CALL),
                STATUS_TITLE_CHARS,
            );
            match stopped.server {
                ServerStop::Owed { .. } => Some(text::stop_owed(&title)),
                ServerStop::Refused => Some(text::stop_refused(&title)),
                ServerStop::Recorded => None,
            }
        })
        .map(MenuEntry::Status)
        .collect()
}

/// Stop under each live call. While a server read fails, Stop for each call of the last
/// answered read, named, since the status row names no call then: the Mac stops them without
/// the server. Reconnect when a server read failed, or when the drainer waits for the user to
/// fix the token or the address.
pub(super) fn call_entries(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    match &state.call {
        Feed::Read(CallNow::Live { first, others }) if others.is_empty() => {
            entries.push(action(text::STOP_RECORDING, stop_action(first), None));
        }
        Feed::Read(live @ CallNow::Live { .. }) => entries.extend(named_stops(live)),
        Feed::Failed(_) => entries.extend(named_stops(&state.last_live)),
        Feed::Loading | Feed::Read(CallNow::Idle) => {}
    }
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

fn stop_action(live: &LiveCallRow) -> TrayAction {
    TrayAction::StopCall {
        target: live.stop.clone(),
        title: live.title.clone(),
    }
}

fn title_of(live: &LiveCallRow) -> &str {
    live.title.as_deref().unwrap_or(text::UNTITLED_CALL)
}
