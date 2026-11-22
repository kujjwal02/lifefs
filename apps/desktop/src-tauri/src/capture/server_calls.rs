//! Follows the server's live calls for the Meet sessions and the huddle that capture on this Mac.
//! The read itself is `live_calls`, which the menu follows too; this side takes each new read to
//! the driver, and hands each session the server ended while it captured to `call_stop`.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::{Arc, PoisonError};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use super::server_view::ServerEnd;
use super::{CaptureDriver, Driven};
use crate::live_calls::{LiveCalls, LiveCallsRead};
use crate::server_replies::CallView;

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
            } => (
                *at,
                Listed {
                    meet: listed_sessions(calls, SourceKind::Meet),
                    huddle: listed_sessions(calls, SourceKind::SlackHuddle),
                },
            ),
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
                        crate::call_stop::follow_server_end(
                            &app,
                            end.source,
                            &end.call_id,
                            end.session_id,
                        )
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

/// The live calls of one read, as the call id of each session they hold, by source.
struct Listed {
    meet: BTreeMap<String, String>,
    huddle: BTreeMap<String, String>,
}

fn listed_sessions(calls: &[CallView], source: SourceKind) -> BTreeMap<String, String> {
    calls
        .iter()
        .filter(|call| call.source == source)
        .flat_map(|call| {
            call.session_ids
                .iter()
                .map(|session_id| (session_id.clone(), call.id.clone()))
        })
        .collect()
}

impl CaptureDriver {
    /// Breaks once the app is quitting: no capture is driven after that.
    fn take_server_read(
        &self,
        listed: &Listed,
        read_at: Timestamp,
    ) -> ControlFlow<(), Vec<ServerEnd>> {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *driven {
            Driven::Driving(driving) => {
                let mut ends = driving.meet.take_server_read(&listed.meet, read_at);
                ends.extend(
                    driving
                        .huddle_server
                        .take_server_read(&listed.huddle, read_at),
                );
                ControlFlow::Continue(ends)
            }
            Driven::Closing | Driven::Closed => ControlFlow::Break(()),
        }
    }
}
