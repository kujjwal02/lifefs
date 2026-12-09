//! The rows for the calls stopped here: the Stop status, and Resume while the source holds the
//! session.

use super::call_rows::is_held_here;
use super::{MenuEntry, STATUS_TITLE_CHARS, TrayAction, TrayState, shorten, text};
use crate::call_stop::ResumePress;
use crate::call_stop::owed_stops::{MenuStop, PressedIn};
use crate::call_stop::server_stop::ServerStop;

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

fn title_of_stop(stopped: &MenuStop) -> &str {
    stopped
        .title
        .as_deref()
        .unwrap_or_else(|| super::call_rows::untitled(stopped.source))
}
