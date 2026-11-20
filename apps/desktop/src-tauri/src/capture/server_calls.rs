//! Reads the server's live calls for the Meet sessions it still holds. The menu reads the same
//! route on its own loop; this one runs beside capture, so a menu change cannot stop it.

use std::collections::BTreeSet;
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
                driver.take_server_read(&listed, read_at);
            }
            Err(error) => {
                crate::log::debug(error.kind(), "the live calls did not load for capture");
            }
        }
        tokio::time::sleep(READ_EVERY).await;
    }
}

impl CaptureDriver {
    fn take_server_read(&self, listed: &BTreeSet<String>, read_at: Timestamp) {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *driven {
            Driven::Driving(driving) => driving.meet.take_server_read(listed, read_at),
            Driven::Closing | Driven::Closed => {}
        }
    }
}
