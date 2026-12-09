//! When the next reconcile pass runs. In a call a pass runs every 500 ms. With no call a full pass
//! runs every 2 s, and anything that can start or resume a call wakes one at once: a row in the
//! outbox (a Meet start, a popup or menu Resume, from the native host or this app) or an
//! in-process change (the huddle reader's state, a huddle Stop or Resume, a server end's cause).
//!
//! The native host is another process, so its rows cannot notify this one. A probe reads the
//! outbox's write mark as often as a pass runs in a call, so a call start waits no longer with
//! no call than a Stop waits in one, and a probe that finds no write costs one shared-memory read.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use lifefs_outbox::{Outbox, WriteMark};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::mac_calls::{CallPresence, MacCallsFollower};

/// A popup Stop reaches the outbox in well under a second, so 500 ms in a call bounds what is
/// recorded after it.
const IN_CALL_PASS_EVERY: Duration = Duration::from_millis(500);
/// With no call a full pass only catches what no wake reports, such as a refused start's retry
/// time or a quiet tab's expiry.
const IDLE_PASS_EVERY: Duration = Duration::from_secs(2);
const OUTBOX_PROBE_EVERY: Duration = IN_CALL_PASS_EVERY;

/// An in-process change the reconcile acts on at once. Cloning shares one wake; wakes that land
/// while a pass runs fold into one more pass.
#[derive(Clone, Default)]
pub struct ReconcileWake(Arc<Notify>);

impl ReconcileWake {
    pub fn wake(&self) {
        self.0.notify_one();
    }
}

/// The outbox writes a probe has seen.
enum OutboxWrites {
    Watched {
        /// A connection of its own, so the app's own writes move the mark too.
        outbox: Outbox,
        seen: SeenMark,
    },
    /// The probe connection did not open, so the idle pace falls back to the in-call pace.
    Unwatched,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeenMark {
    Unread,
    Read(WriteMark),
}

impl OutboxWrites {
    fn open(outbox_path: &Path) -> Self {
        match Outbox::open(outbox_path) {
            Ok(outbox) => {
                let mut writes = Self::Watched {
                    outbox,
                    seen: SeenMark::Unread,
                };
                writes.has_moved();
                writes
            }
            Err(_) => {
                crate::log::warn(
                    "outbox.open_failed",
                    "the outbox write probe did not open, so the idle reconcile runs every 500 ms",
                );
                Self::Unwatched
            }
        }
    }

    /// Whether another connection committed since the last probe. An unreadable mark counts as
    /// a write: a needless pass is the safe side.
    fn has_moved(&mut self) -> bool {
        match self {
            Self::Watched { outbox, seen } => {
                let now = outbox.write_mark().map_or(SeenMark::Unread, SeenMark::Read);
                let has_moved = now != *seen || now == SeenMark::Unread;
                *seen = now;
                has_moved
            }
            Self::Unwatched => true,
        }
    }

    const fn idle_pass_every(&self) -> Duration {
        match self {
            Self::Watched { .. } => IDLE_PASS_EVERY,
            Self::Unwatched => IN_CALL_PASS_EVERY,
        }
    }
}

/// Everything that can bring the next pass forward.
pub(super) struct PassWakes {
    outbox_writes: OutboxWrites,
    wake: ReconcileWake,
    mac_calls: MacCallsFollower,
}

impl PassWakes {
    pub(super) fn new(
        outbox_path: &Path,
        wake: ReconcileWake,
        mac_calls: MacCallsFollower,
    ) -> Self {
        Self {
            outbox_writes: OutboxWrites::open(outbox_path),
            wake,
            mac_calls,
        }
    }

    /// Returns when the next pass is due: at the pace the live calls set, or at once on a wake.
    pub(super) async fn next_pass(&mut self) {
        let pass_every = match self.mac_calls.presence() {
            CallPresence::CallLive => IN_CALL_PASS_EVERY,
            CallPresence::NoCall => self.outbox_writes.idle_pass_every(),
        };
        let pass_due = Instant::now() + pass_every;
        loop {
            let probe_at = (Instant::now() + OUTBOX_PROBE_EVERY).min(pass_due);
            tokio::select! {
                () = tokio::time::sleep_until(probe_at) => {
                    // The mark is read on the async worker: it is a read of shared memory, and a
                    // blocking task per probe would cost more than the read.
                    if Instant::now() >= pass_due || self.outbox_writes.has_moved() {
                        return;
                    }
                }
                () = self.wake.0.notified() => return,
            }
        }
    }
}
