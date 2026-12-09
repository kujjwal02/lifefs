//! The desktop's live detector feed. One `lifefs_detectors::Host` reads the telemetry lines of the
//! app and its helpers, and every change it finds goes to the subscribers: notifications, the
//! tray and the extension's call status. Readers ask for a call's snapshot rather than keep
//! their own copy of call state.
#![expect(dead_code, reason = "the mc port's detectors stream starts the feed; the alerts and tray streams read it")]

use std::sync::{Arc, Mutex, PoisonError};

use lifefs_detectors::{CallSnapshot, Host, HostOutput, TraceKey};
use tokio::sync::broadcast;

/// Slow subscribers lag and skip outputs rather than hold up the feed; each one reads the
/// current state back through `snapshot`.
const FEED_CAPACITY: usize = 256;

/// Held in Tauri state. Cloning shares the same host and channel.
#[derive(Clone)]
pub struct DetectorFeed {
    host: Arc<Mutex<Host>>,
    outputs: broadcast::Sender<Arc<HostOutput>>,
}

impl DetectorFeed {
    pub fn new() -> Self {
        let (outputs, _) = broadcast::channel(FEED_CAPACITY);
        Self { host: Arc::new(Mutex::new(Host::new())), outputs }
    }

    /// Every feed's edges and notices from now on, oldest first.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<HostOutput>> {
        self.outputs.subscribe()
    }

    pub fn snapshot(&self, call: &TraceKey) -> Option<CallSnapshot> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner).snapshot(call)
    }

    /// The calls the host holds, open or ended and not yet forgotten.
    pub fn calls(&self) -> Vec<TraceKey> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner).calls()
    }
}
