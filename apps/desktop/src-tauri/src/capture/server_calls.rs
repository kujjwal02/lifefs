//! Follows the server's live calls for the Meet sessions it still holds. The read itself is
//! `live_calls`, which the menu follows too; this side only takes each new read to the driver.

use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::sync::{Arc, PoisonError};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use super::{CaptureDriver, Driven};
use crate::live_calls::{LiveCalls, LiveCallsRead};

/// Takes each read until the app quits. A failed read changes nothing: the tab's lines still end
/// a call.
pub(super) async fn follow_server_calls(app: AppHandle, driver: Arc<CaptureDriver>) {
    let mut reads = app.state::<LiveCalls>().subscribe();
    // A read that landed before this task started still counts.
    reads.mark_changed();
    while reads.changed().await.is_ok() {
        let read = Arc::clone(&reads.borrow_and_update());
        let (read_at, listed) = match &*read {
            LiveCallsRead::NotRead => continue,
            LiveCallsRead::Read {
                calls: Err(error), ..
            } => {
                crate::log::debug(error.kind(), "the live calls did not load for capture");
                continue;
            }
            LiveCallsRead::Read {
                at,
                calls: Ok(calls),
            } => {
                let listed: BTreeSet<String> = calls
                    .iter()
                    .filter(|call| call.source == SourceKind::Meet)
                    .flat_map(|call| call.session_ids.iter().cloned())
                    .collect();
                (*at, listed)
            }
        };
        // The reconcile holds the driver's lock while the supervisor stops a helper, which can
        // take seconds, so the wait runs off the async workers.
        let driver = Arc::clone(&driver);
        let flow =
            tauri::async_runtime::spawn_blocking(move || driver.take_server_read(&listed, read_at))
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
