//! The reader thread's notices, in its order: the ones the app acts on step the reader's view
//! and its cursor on one task; the rest are logged on the reader thread.

use lifefs_huddle_captions::{HuddleId, HuddleWindow, Notice, ReaderState};
use std::sync::{Arc, PoisonError};
use tokio::sync::mpsc;

use super::cursor::CursorEvent;
use super::reader_view::ReaderEvent;
use super::{HuddleControl, HuddleWindowSeen};

/// What reaches the notice task, in the reader's order.
pub(super) enum ReaderMessage {
    View(ReaderEvent),
    /// The outbox took lines; the reader stands here now.
    CursorMoved(Box<ReaderState>),
    /// The open huddle started while `slack-huddle` was paused, so nothing of it is recorded.
    Declined(Box<ReaderState>),
    /// The huddle content showed in this window. Video records it.
    WindowFound {
        huddle_id: HuddleId,
        window: HuddleWindow,
    },
}

/// The notices the app acts on. The rest are logged here, on the reader thread.
pub(super) fn reader_message(notice: Notice) -> Option<ReaderMessage> {
    let event = match notice {
        Notice::StateAdvanced(state) => return Some(ReaderMessage::CursorMoved(Box::new(state))),
        Notice::HuddleDeclined { reader } => {
            return Some(ReaderMessage::Declined(Box::new(reader)));
        }
        Notice::PermissionMissing => ReaderEvent::PermissionMissing,
        Notice::PermissionGranted => ReaderEvent::PermissionGranted,
        Notice::HuddleStarted { huddle_id, .. } => ReaderEvent::HuddleStarted { huddle_id },
        Notice::HuddleEnded { huddle_id, .. } => ReaderEvent::HuddleEnded { huddle_id },
        Notice::Health { state, .. } => {
            tracing::info!(huddle.health = state.as_str(), "huddle health changed");
            return None;
        }
        Notice::OutboxRefused { .. } => {
            crate::log::error(
                "huddle.outbox_refused",
                "the outbox refused a huddle line; the reader keeps it",
            );
            return None;
        }
        Notice::Problem { .. } => {
            crate::log::warn(
                "huddle.layout_invalid",
                "a huddle layout profile is invalid",
            );
            return None;
        }
        Notice::HuddleWindowFound { huddle_id, window } => {
            return Some(ReaderMessage::WindowFound { huddle_id, window });
        }
        Notice::CaptionsRead { .. } => return None,
    };
    Some(ReaderMessage::View(event))
}

/// Applies events to the view and the cursor. An ended huddle's cursor is `Closed`, and a late
/// move of that huddle (its last lines drained after the end) keeps it so.
pub(super) async fn follow_notices(
    control: Arc<HuddleControl>,
    mut received: mpsc::UnboundedReceiver<ReaderMessage>,
) {
    let step_cursor = |event: CursorEvent| {
        control
            .cursor
            .send_modify(|cursor| *cursor = cursor.clone().step(event));
    };
    let mut ended: Vec<HuddleId> = Vec::new();
    while let Some(message) = received.recv().await {
        match message {
            ReaderMessage::CursorMoved(state) if ended.contains(&state.huddle_id) => {}
            ReaderMessage::CursorMoved(state) => step_cursor(CursorEvent::Moved(*state)),
            ReaderMessage::Declined(state) => {
                control.apply(ReaderEvent::HuddleDeclined {
                    huddle_id: state.huddle_id.clone(),
                });
                step_cursor(CursorEvent::Declined(*state));
            }
            ReaderMessage::View(event) => {
                if let ReaderEvent::HuddleEnded { huddle_id } = &event {
                    ended.push(huddle_id.clone());
                    step_cursor(CursorEvent::Ended);
                }
                control.apply(event);
            }
            ReaderMessage::WindowFound { huddle_id, window } => {
                *control
                    .window
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    HuddleWindowSeen::Seen { huddle_id, window };
            }
        }
    }
}
