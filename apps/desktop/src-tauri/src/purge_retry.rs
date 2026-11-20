//! Retry for a refused media purge (decision 79). Settings lists the calls whose files the last
//! purge kept; Retry runs the purge pass now instead of at its next six-hour check.

use std::sync::Arc;

use tauri::State;
use tokio::sync::Notify;

/// Wakes the purge loop. A wake while a pass runs is kept, so that pass is followed by one more.
#[derive(Debug, Default)]
pub struct PurgeWake(Arc<Notify>);

impl PurgeWake {
    /// What the purge loop waits on beside its timer.
    #[must_use]
    pub fn waiter(&self) -> Arc<Notify> {
        Arc::clone(&self.0)
    }
}

/// Runs the media purge pass now. The Settings list reads the server again to see the outcome.
#[tauri::command]
#[specta::specta]
// Tauri hands commands their `State` by value.
#[allow(clippy::needless_pass_by_value)]
pub fn retry_media_purge(wake: State<'_, PurgeWake>) {
    wake.0.notify_one();
}
