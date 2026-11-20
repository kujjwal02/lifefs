//! Reads the server's live calls for the Meet sessions it still holds. The menu reads the same
//! route on its own loop in `server_watch`. This loop is apart so that capture does not wait on
//! the menu's other reads, which run in sequence in that loop.

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use super::{CaptureDriver, Driven};
use crate::DesktopState;

/// A server end reaches the capture this long after it, at most.
const READ_EVERY: Duration = Duration::from_secs(10);

/// Reads until the app quits. A failed read changes nothing: the tab's lines still end a call.
pub(super) async fn follow_server_calls(app: AppHandle, driver: Arc<CaptureDriver>) {
    loop {
        let read_at = Timestamp::now();
        let server = app.state::<DesktopState>().server();
        match server.live_calls().await {
            Ok(calls) => {
                let listed: BTreeSet<String> = calls
                    .into_iter()
                    .filter(|call| call.source == SourceKind::Meet)
                    .flat_map(|call| call.session_ids)
                    .collect();
                // The reconcile holds the driver's lock while the supervisor stops a helper,
                // which can take seconds, so the wait runs off the async workers.
                let driver = Arc::clone(&driver);
                let flow = tauri::async_runtime::spawn_blocking(move || {
                    driver.take_server_read(&listed, read_at)
                })
                .await;
                match flow {
                    Ok(ControlFlow::Continue(())) => {}
                    Ok(ControlFlow::Break(())) => return,
                    Err(_) => crate::log::error(
                        "capture.server_read_panicked",
                        "taking the server's live calls panicked",
                    ),
                }
            }
            Err(error) => {
                crate::log::debug(error.kind(), "the live calls did not load for capture");
            }
        }
        tokio::time::sleep(READ_EVERY).await;
    }
}

impl CaptureDriver {
    /// Breaks once the app is quitting: no capture is driven after that.
    fn take_server_read(&self, listed: &BTreeSet<String>, read_at: Timestamp) -> ControlFlow<()> {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *driven {
            Driven::Driving(driving) => {
                driving.meet.take_server_read(listed, read_at);
                ControlFlow::Continue(())
            }
            Driven::Closing | Driven::Closed => ControlFlow::Break(()),
        }
    }
}
