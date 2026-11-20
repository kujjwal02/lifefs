//! The outbox as the menu sees it: whether uploads flow, the rows the server refused for good and
//! a way to send them again, and the huddle reader's secret file.

use std::sync::Arc;

use lifefs_outbox::Outbox;

use crate::huddle::{HuddleControl, HuddleKey};
use crate::outbox_drain::{Drain, DrainControl, PauseCause, on_outbox};
use tauri::{AppHandle, Manager as _};

/// The outbox the drainer empties, shared with the menu's Stop, and the drainer's state. Absent
/// when the outbox did not open.
pub struct SharedOutbox {
    pub outbox: Arc<Outbox>,
    pub drain: Arc<DrainControl>,
}

/// What the menu shows about uploads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadsStatus {
    pub now: UploadsNow,
    /// Rows the server refused for good. They stay on this Mac and never hold the rows behind
    /// them. `requeue_rejected` sends them again.
    pub rejected_rows: u32,
    pub huddle_key: HuddleKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadsNow {
    Flowing,
    /// The drainer waits for the user; `waiting_rows` rows wait on this Mac meanwhile.
    Paused {
        cause: PauseCause,
        waiting_rows: u32,
    },
    /// Sessions are held behind a row the server keeps failing on.
    Retrying {
        waiting_rows: u32,
    },
}

/// The outbox's state now. `None` when the outbox did not open or could not be read.
pub async fn status(app: &AppHandle) -> Option<UploadsStatus> {
    // First, because each call also retries an unreadable huddle secret, even when the outbox
    // read below fails.
    let huddle_key = app
        .try_state::<Arc<HuddleControl>>()
        .map_or(HuddleKey::Usable, |control| control.key_status());
    let shared = app.try_state::<SharedOutbox>()?;
    let (pending, refused, stuck) = on_outbox(&shared.outbox, |outbox| {
        Ok((
            outbox.pending_count()?,
            outbox.refused_rows()?,
            outbox.stuck_sessions()?,
        ))
    })
    .await?;
    let stuck_rows: u64 = stuck.iter().map(|session| session.waiting_rows).sum();
    let now = match shared.drain.drain() {
        Drain::Paused { cause } => UploadsNow::Paused {
            cause,
            waiting_rows: clamp(pending),
        },
        Drain::Draining | Drain::Idle | Drain::BackingOff { .. } if stuck_rows > 0 => {
            UploadsNow::Retrying {
                waiting_rows: clamp(stuck_rows),
            }
        }
        Drain::Draining | Drain::Idle | Drain::BackingOff { .. } => UploadsNow::Flowing,
    };
    Some(UploadsStatus {
        now,
        rejected_rows: clamp(refused.iter().map(|group| group.rows).sum()),
        huddle_key,
    })
}

/// Sends every refused row again, for example after a server fix, and wakes the drainer.
/// Returns how many went back, or `None` when the outbox could not be written.
pub async fn requeue_rejected(app: &AppHandle) -> Option<u64> {
    let shared = app.try_state::<SharedOutbox>()?;
    let requeued = on_outbox(&shared.outbox, Outbox::requeue_rejected).await?;
    shared.drain.wake();
    Some(requeued)
}

/// Wakes a paused or backing-off drainer, after a reconnect.
pub fn wake_drainer(app: &AppHandle) {
    if let Some(shared) = app.try_state::<SharedOutbox>() {
        shared.drain.wake();
    }
}

fn clamp(rows: u64) -> u32 {
    u32::try_from(rows).unwrap_or(u32::MAX)
}
