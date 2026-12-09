//! The reader thread's notices, in its order: the ones the app acts on step the reader's view,
//! its cursor and the huddle's detector lines on one task, and tell the user what they can act
//! on; the rest are logged on the reader thread.

use jiff::Timestamp;
use lifefs_huddle_captions::{HuddleHealth, HuddleId, HuddleWindow, Notice, ReaderState};
use std::sync::{Arc, PoisonError};
use tauri::AppHandle;
use tokio::sync::mpsc;

use super::alerts::{self, HuddleAlert};
use super::call_lines::{CaptionEvent, CaptionLog, HuddleCallLines};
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
    /// Captions of the huddle were read or changed at `at`.
    CaptionsRead {
        huddle_id: HuddleId,
        caption_count: u64,
        at: Timestamp,
    },
    Health {
        huddle_id: HuddleId,
        channel: String,
        state: HuddleHealth,
        reason: String,
    },
    LayoutInvalid {
        message: String,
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
        Notice::Health {
            huddle_id,
            channel,
            state,
            reason,
        } => {
            return Some(ReaderMessage::Health {
                huddle_id,
                channel,
                state,
                reason,
            });
        }
        Notice::OutboxRefused { .. } => {
            crate::log::error(
                "huddle.outbox_refused",
                "the outbox refused a huddle line; the reader keeps it",
            );
            return None;
        }
        Notice::Problem { message } => return Some(ReaderMessage::LayoutInvalid { message }),
        Notice::HuddleWindowFound { huddle_id, window } => {
            return Some(ReaderMessage::WindowFound { huddle_id, window });
        }
        Notice::CaptionsRead {
            huddle_id,
            caption_lines,
        } => {
            return Some(ReaderMessage::CaptionsRead {
                huddle_id,
                caption_count: caption_lines,
                at: Timestamp::now(),
            });
        }
    };
    Some(ReaderMessage::View(event))
}

/// What the notice task needs besides the view and the cursor.
pub(super) struct NoticeTask {
    pub(super) app: AppHandle,
    /// `None` when the call log key did not load: the huddle then logs no detector line.
    pub(super) call_lines: Option<HuddleCallLines>,
}

/// Applies events to the view and the cursor. An ended huddle's cursor is `Closed`, and a late
/// move of that huddle (its last lines drained after the end) keeps it so.
pub(super) async fn follow_notices(
    control: Arc<HuddleControl>,
    task: NoticeTask,
    mut received: mpsc::UnboundedReceiver<ReaderMessage>,
) {
    let mut follower = Follower {
        control,
        task,
        ended: Vec::new(),
        captions: CaptionLog::NoHuddle,
        told_partly_read: Vec::new(),
    };
    while let Some(message) = received.recv().await {
        follower.take(message);
    }
}

struct Follower {
    control: Arc<HuddleControl>,
    task: NoticeTask,
    ended: Vec<HuddleId>,
    captions: CaptionLog,
    /// The huddles told "partly read", so a health that flips back and forth tells it once.
    told_partly_read: Vec<HuddleId>,
}

impl Follower {
    fn take(&mut self, message: ReaderMessage) {
        match message {
            ReaderMessage::CursorMoved(state) if self.ended.contains(&state.huddle_id) => {}
            ReaderMessage::CursorMoved(state) => self.step_cursor(CursorEvent::Moved(*state)),
            ReaderMessage::Declined(state) => {
                self.control.apply(ReaderEvent::HuddleDeclined {
                    huddle_id: state.huddle_id.clone(),
                });
                self.step_cursor(CursorEvent::Declined(*state));
            }
            ReaderMessage::View(event) => self.take_view(event),
            ReaderMessage::WindowFound { huddle_id, window } => {
                *self
                    .control
                    .window
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    HuddleWindowSeen::Seen { huddle_id, window };
            }
            ReaderMessage::CaptionsRead {
                huddle_id,
                caption_count,
                at,
            } => self.log_captions(CaptionEvent::Read {
                huddle_id,
                caption_count,
                at,
            }),
            ReaderMessage::Health {
                huddle_id,
                channel,
                state,
                reason,
            } => self.take_health(
                huddle_id,
                state,
                HuddleAlert::PartlyRead { channel, reason },
            ),
            ReaderMessage::LayoutInvalid { message } => {
                alerts::notify(&self.task.app, HuddleAlert::LayoutInvalid { message });
            }
        }
    }

    fn take_view(&mut self, event: ReaderEvent) {
        match &event {
            ReaderEvent::HuddleEnded { huddle_id } => {
                self.ended.push(huddle_id.clone());
                self.step_cursor(CursorEvent::Ended);
                self.told_partly_read.retain(|told| told != huddle_id);
                self.log_captions(CaptionEvent::Ended {
                    huddle_id: huddle_id.clone(),
                });
            }
            ReaderEvent::PermissionMissing => {
                alerts::notify(&self.task.app, HuddleAlert::PermissionMissing);
            }
            ReaderEvent::KeyUnreadable { .. }
            | ReaderEvent::KeyLoaded
            | ReaderEvent::CursorUnreadable
            | ReaderEvent::CursorLoaded
            | ReaderEvent::PermissionGranted
            | ReaderEvent::NoWindowYet
            | ReaderEvent::HuddleStarted { .. }
            | ReaderEvent::HuddleDeclined { .. } => {}
        }
        self.control.apply(event);
    }

    /// Logs the health line, and tells the user the first time the huddle is partly read.
    fn take_health(&mut self, huddle_id: HuddleId, state: HuddleHealth, partly_read: HuddleAlert) {
        if let Some(call_lines) = &self.task.call_lines {
            call_lines.log_health(&huddle_id, state);
        }
        if state == HuddleHealth::Degraded && !self.told_partly_read.contains(&huddle_id) {
            self.told_partly_read.push(huddle_id);
            alerts::notify(&self.task.app, partly_read);
        }
    }

    fn step_cursor(&self, event: CursorEvent) {
        self.control
            .cursor
            .send_modify(|cursor| *cursor = cursor.clone().step(event));
    }

    /// Steps the caption log and writes the line it owes now.
    fn log_captions(&mut self, event: CaptionEvent) {
        let huddle_id = match &event {
            CaptionEvent::Read { huddle_id, .. } | CaptionEvent::Ended { huddle_id } => {
                huddle_id.clone()
            }
        };
        let captions = std::mem::replace(&mut self.captions, CaptionLog::NoHuddle);
        let (next, line) = captions.step(event);
        self.captions = next;
        if let (Some(call_lines), Some(line)) = (&self.task.call_lines, line) {
            call_lines.log_captions(&huddle_id, line);
        }
    }
}
