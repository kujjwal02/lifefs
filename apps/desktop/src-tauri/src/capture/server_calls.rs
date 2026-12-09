//! Follows the server's live calls for the Meet sessions and the huddle that capture on this Mac.
//! The read itself is `live_calls`, which the menu follows too; this side takes each new read to
//! the driver, hands each session the server ended to `call_stop`, and takes the end's cause
//! back to the driver.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::{Arc, PoisonError};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use super::server_view::{ServerEnd, ServerEndCause};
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
                calls: Err(failure),
                ..
            } => {
                crate::log::debug(failure.kind(), "the live calls did not load for capture");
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
        let reader = Arc::clone(&driver);
        let flow =
            tauri::async_runtime::spawn_blocking(move || reader.take_server_read(&listed, read_at))
                .await;
        match flow {
            Ok(ControlFlow::Continue(ends)) => {
                for end in ends {
                    tauri::async_runtime::spawn(follow_end(app.clone(), Arc::clone(&driver), end));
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

/// Reads why the server ended one session's call, relays a Stop to it, and hands the cause to
/// the driver.
async fn follow_end(app: AppHandle, driver: Arc<CaptureDriver>, end: ServerEnd) {
    let cause = crate::call_stop::follow_server_end(
        &app,
        end.source,
        &end.call_id,
        end.session_id.clone(),
        end.capture,
    )
    .await;
    // The driver's lock can wait for a supervisor stop, so the wait runs off the async workers.
    let taken =
        tauri::async_runtime::spawn_blocking(move || driver.take_end_cause(&end, cause)).await;
    if taken.is_err() {
        crate::log::error(
            "capture.end_cause_panicked",
            "taking a server end's cause panicked",
        );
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

    /// Takes why the server ended a session's call, and wakes the reconcile to act on it: a
    /// session kept past its tab's silence keeps no pace of its own.
    fn take_end_cause(&self, end: &ServerEnd, cause: ServerEndCause) {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let driving = match &mut *driven {
            Driven::Driving(driving) => driving,
            Driven::Closing | Driven::Closed => return,
        };
        match end.source {
            SourceKind::Meet => {
                driving
                    .meet
                    .take_end_cause(&end.session_id, &end.call_id, cause);
                self.reconcile_wake.wake();
            }
            // The huddle's audio follows the reader's cursor, which a Stop moves.
            SourceKind::SlackHuddle
            | SourceKind::GoogleCalendar
            | SourceKind::McLegacy
            | SourceKind::CallAudio => {}
        }
    }
}
