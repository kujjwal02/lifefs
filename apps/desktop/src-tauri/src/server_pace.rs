//! How often the menu's server reads run. The owner keeps the app open all day, mostly with no
//! call, so an idle app reads the server a third as often as one in a call. User actions do not
//! wait for the pace: Stop, Reconnect and Retry read at once (`server_watch::refresh`,
//! `live_calls::read_soon`), and a new capture session on this Mac wakes the live calls read.

use std::time::{Duration, Instant};

use tauri::AppHandle;

/// Whether a call is under way, as the menu knows it: the server's last answered read listed a
/// live call, or a capture session runs on this Mac that the server may not list yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPresence {
    NoCall,
    InCall,
}

/// The time between two server reads for `presence`.
#[must_use]
pub const fn read_interval(presence: CallPresence) -> Duration {
    match presence {
        CallPresence::NoCall => Duration::from_secs(30),
        // A server end reaches the capture and the menu this long after it, at most.
        CallPresence::InCall => Duration::from_secs(10),
    }
}

/// A wait checks the presence again this often, so a call that starts in an idle wait moves to
/// the in-call pace within the in-call interval.
const PRESENCE_CHECK_EVERY: Duration = read_interval(CallPresence::InCall);

/// Waits until the next read is due after a read that started at `read_at`.
pub async fn wait_for_next_read(app: &AppHandle, read_at: Instant) {
    loop {
        let due_at = read_at + read_interval(crate::tray::call_presence(app));
        let Some(left) = due_at
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        else {
            return;
        };
        tokio::time::sleep(left.min(PRESENCE_CHECK_EVERY)).await;
    }
}
