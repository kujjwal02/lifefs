//! The call rows at the top: the status line, Stop for each live call, and Reconnect when the
//! server does not answer or the drainer waits for the user.

use super::{Feed, MenuEntry, STATUS_TITLE_CHARS, TrayAction, TrayState, action, shorten};
use crate::call_stop::StopTarget;
use crate::uploads::{UploadsNow, UploadsStatus};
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
}

/// The disabled first row: the live call with its start time in IST, or why there is none.
pub(super) fn status_line(call: &Feed<CallNow>) -> String {
    match call {
        Feed::Loading => "Checking for a call…".to_owned(),
        Feed::Failed(failure) => failure.text().to_owned(),
        Feed::Read(CallNow::Idle) => "No call right now".to_owned(),
        Feed::Read(CallNow::Live { first, others }) => {
            let phase = match first.phase {
                CallPhase::Detected => "Call detected",
                CallPhase::Recording => "● Recording",
                CallPhase::Paused => "Paused",
            };
            let since = first
                .started_at
                .to_zoned(telemetry::timeline::ist())
                .strftime("%H:%M");
            let more = match others.len() {
                0 => String::new(),
                count => format!(" (+{count})"),
            };
            format!(
                "{phase}: {} · since {since}{more}",
                shorten(title_of(first), STATUS_TITLE_CHARS)
            )
        }
    }
}

/// Stop under each live call. Reconnect when a server read failed, or when the drainer waits
/// for the user to fix the token or the address.
pub(super) fn call_entries(state: &TrayState) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if let Feed::Read(CallNow::Live { first, others }) = &state.call {
        if others.is_empty() {
            entries.push(action(
                "Stop recording",
                TrayAction::StopCall(first.stop.clone()),
                None,
            ));
        } else {
            entries.extend(
                std::iter::once(first)
                    .chain(others)
                    .map(|live| MenuEntry::Action {
                        text: format!(
                            "Stop recording: {}",
                            shorten(title_of(live), STATUS_TITLE_CHARS)
                        ),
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
        entries.push(action("Reconnect to server", TrayAction::Reconnect, None));
    }
    entries
}

fn title_of(live: &LiveCallRow) -> &str {
    live.title.as_deref().unwrap_or("Untitled call")
}
