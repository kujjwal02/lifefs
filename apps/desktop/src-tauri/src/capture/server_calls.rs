//! Follows the server's live calls for the Meet sessions it still holds. The read itself is
//! `live_calls`, which the menu follows too; this side takes each new read to the driver, and
//! hands each session the server ended under a capturing tab to `call_stop`.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::{Arc, PoisonError};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use super::meet_calls::ServerEnd;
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
                let listed: BTreeMap<String, String> = calls
                    .iter()
                    .filter(|call| call.source == SourceKind::Meet)
                    .flat_map(|call| {
                        call.session_ids
                            .iter()
                            .map(|session_id| (session_id.clone(), call.id.clone()))
                    })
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
            Ok(ControlFlow::Continue(ends)) => {
                for end in ends {
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        crate::call_stop::follow_server_end(&app, &end.call_id, end.session_id)
                            .await;
                    });
                }
            }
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
    fn take_server_read(
        &self,
        listed: &BTreeMap<String, String>,
        read_at: Timestamp,
    ) -> ControlFlow<(), Vec<ServerEnd>> {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *driven {
            Driven::Driving(driving) => {
                ControlFlow::Continue(driving.meet.take_server_read(listed, read_at))
            }
            Driven::Closing | Driven::Closed => ControlFlow::Break(()),
        }
    }
}
