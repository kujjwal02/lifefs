//! The outbox commands: its status for the tray and the inspector, sending refused rows again,
//! and the stop requests that pass through it after the server ends a call.

// Tauri hands commands their `AppHandle` by value.
#![allow(clippy::needless_pass_by_value)]

use std::sync::Arc;

use lifefs_outbox::{Outbox, RowFault};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use super::CommandError;
use crate::huddle::HuddleControl;
use crate::outbox_drain::{Drain, DrainControl, on_outbox};

/// The outbox the drainer empties, shared with the tray's Stop, and the drainer's state. Absent
/// when the outbox did not open.
pub struct SharedOutbox {
    pub outbox: Arc<Outbox>,
    pub drain: Arc<DrainControl>,
}

/// Asks the Meet tab capturing `session_id` to stop: the native host reads the request from the
/// outbox and tells the extension. The server has already ended the call.
#[tauri::command]
#[specta::specta]
pub async fn request_tab_stop(app: AppHandle, session_id: String) -> Result<(), CommandError> {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        return Err(CommandError::new(
            "The call ended, but the Meet tab keeps capturing: the outbox did not open.",
        ));
    };
    on_outbox(&shared.outbox, move |outbox| {
        outbox.request_stop(&session_id)
    })
    .await
    .ok_or_else(|| CommandError::new("The call ended, but the Meet tab could not be told to stop."))
}

/// Stops sending the huddle whose id is `session_id`, after the server ended its call. A huddle
/// the reader no longer follows is left alone.
#[tauri::command]
#[specta::specta]
pub fn request_huddle_stop(app: AppHandle, session_id: String) {
    if let Some(control) = app.try_state::<Arc<HuddleControl>>() {
        control.stop(session_id);
    }
}

/// The drainer's state and the rows it holds, for the tray and the inspector.
#[derive(Debug, Serialize, specta::Type)]
pub struct OutboxStatus {
    pub drain: Drain,
    /// Rows waiting for the drainer, deferred rows included.
    pub pending: u32,
    /// Rows the server refused for good, by fault. They stay on this Mac and never hold the rows
    /// behind them. `requeue_rejected_uploads` sends them again.
    pub refused: Vec<RefusedUpload>,
    /// Sessions held behind a row the server keeps failing on, oldest first.
    pub stuck: Vec<StuckUpload>,
    pub huddle_key: HuddleKey,
}

/// Whether the huddle reader can use its channel secret file. `Unreadable` means huddle capture
/// is off until the user fixes the file at `path` and restarts lifefs.
#[derive(Debug, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HuddleKey {
    Usable,
    Unreadable { path: String },
}

/// Why the server refuses a row for good, in the tray's words.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UploadFault {
    Invalid,
    Conflict,
    TooLarge,
}

impl From<RowFault> for UploadFault {
    fn from(fault: RowFault) -> Self {
        match fault {
            RowFault::Invalid => Self::Invalid,
            RowFault::Conflict => Self::Conflict,
            RowFault::TooLarge => Self::TooLarge,
        }
    }
}

/// The rows the server refused for one fault.
#[derive(Debug, Serialize, specta::Type)]
pub struct RefusedUpload {
    pub fault: UploadFault,
    pub rows: u32,
    /// UTC, RFC 3339: when the oldest of them was enqueued.
    pub since: String,
}

/// One session whose oldest row failed on a working server and is being retried.
#[derive(Debug, Serialize, specta::Type)]
pub struct StuckUpload {
    pub waiting_rows: u32,
    /// UTC, RFC 3339: when its oldest waiting row was enqueued.
    pub waiting_since: String,
}

#[tauri::command]
#[specta::specta]
pub async fn outbox_status(app: AppHandle) -> Result<OutboxStatus, CommandError> {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        return Err(CommandError::new("The outbox did not open."));
    };
    let (pending, refused, stuck) = on_outbox(&shared.outbox, |outbox| {
        Ok((
            outbox.pending_count()?,
            outbox.refused_rows()?,
            outbox.stuck_sessions()?,
        ))
    })
    .await
    .ok_or_else(|| CommandError::new("The outbox could not be read."))?;
    let huddle_key = app
        .try_state::<Arc<HuddleControl>>()
        .map_or(HuddleKey::Usable, |control| control.key_status());
    Ok(OutboxStatus {
        huddle_key,
        drain: shared.drain.drain(),
        pending: u32::try_from(pending).unwrap_or(u32::MAX),
        refused: refused
            .into_iter()
            .map(|group| RefusedUpload {
                fault: group.fault.into(),
                rows: u32::try_from(group.rows).unwrap_or(u32::MAX),
                since: group.since.to_string(),
            })
            .collect(),
        stuck: stuck
            .into_iter()
            .map(|session| StuckUpload {
                waiting_rows: u32::try_from(session.waiting_rows).unwrap_or(u32::MAX),
                waiting_since: session.waiting_since.to_string(),
            })
            .collect(),
    })
}

/// Sends every refused row again, for example after a server fix. Returns how many went back.
#[tauri::command]
#[specta::specta]
pub async fn requeue_rejected_uploads(app: AppHandle) -> Result<u32, CommandError> {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        return Err(CommandError::new("The outbox did not open."));
    };
    let requeued = on_outbox(&shared.outbox, Outbox::requeue_rejected)
        .await
        .ok_or_else(|| CommandError::new("The refused rows could not be queued again."))?;
    shared.drain.wake();
    Ok(u32::try_from(requeued).unwrap_or(u32::MAX))
}
