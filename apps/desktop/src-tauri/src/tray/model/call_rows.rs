//! The call rows at the top: the status line, Stop for each live call, and Reconnect when the
//! server does not answer or the drainer waits for the user.

use super::{
    Feed, MenuEntry, OwnServerShown, STATUS_TITLE_CHARS, TrayAction, TrayState, action, shorten,
    text,
};
use crate::call_stop::StopTarget;
use crate::uploads::{UploadsNow, UploadsStatus};
use std::collections::BTreeSet;

use jiff::Timestamp;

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
    pub fn without(&self, stopped: &BTreeSet<String>) -> Self {
        match self {
            Self::Idle => Self::Idle,
            Self::Live { first, others } => Self::of(
                std::iter::once(first)
                    .chain(others)
                    .filter(|live| !stopped.contains(&live.stop.call_id))
                    .cloned()
                    .collect(),
            ),
        }
    }
}

/// The disabled first rows: the live call and its start time in IST, or why there is none.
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
            vec![
                text::live_status(
                    first.phase,
                    &shorten(title_of(first), STATUS_TITLE_CHARS),
                    others.len(),
                ),
                text::live_since(&since),
            ]
        }
    };
    rows.into_iter().map(MenuEntry::Status).collect()
}

/// Stop under each live call. Reconnect when a server read failed, or when the drainer waits
/// for the user to fix the token or the address.
pub(super) fn call_entries(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if let Feed::Read(CallNow::Live { first, others }) = &state.call {
        if others.is_empty() {
            entries.push(action(
                text::STOP_RECORDING,
                TrayAction::StopCall(first.stop.clone()),
                None,
            ));
        } else {
            entries.extend(
                std::iter::once(first)
                    .chain(others)
                    .map(|live| MenuEntry::Action {
                        text: text::stop_recording_of(&shorten(title_of(live), STATUS_TITLE_CHARS)),
                        action: TrayAction::StopCall(live.stop.clone()),
                        accelerator: None,
                    }),
            );
        }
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

fn title_of(live: &LiveCallRow) -> &str {
    live.title.as_deref().unwrap_or(text::UNTITLED_CALL)
}
