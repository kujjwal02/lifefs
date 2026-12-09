//! Which calls are live on this Mac. The capture driver hears a call first, from the Meet
//! lines in the outbox and from the huddle reader, so it publishes the set after each reconcile.
//! With call audio off, the menu's own Meet reader publishes it. Every loop whose pace depends on
//! a call reads it here: the reconcile itself, the extension's call status file, the native
//! host's log follower and the host metrics sampler. A call that opens or ends wakes each of
//! them at once, so their idle intervals add no latency at a call's start.
//!
//! A call is live while its source reports it now: a Meet tab heard within
//! `SILENT_SESSION_AFTER`, the huddle the reader follows, or a call whose audio records. A
//! session kept only so a late Resume finds it is not live.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use lifefs_core::CallKey;
use tokio::sync::watch;

/// Whether any call is live on this Mac. Every loop takes its pace from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPresence {
    NoCall,
    CallLive,
}

/// The owner of the live call set. Managed state; cloning shares the set.
#[derive(Clone)]
pub struct MacCalls {
    live: Arc<watch::Sender<BTreeSet<CallKey>>>,
}

impl Default for MacCalls {
    fn default() -> Self {
        Self {
            live: Arc::new(watch::Sender::new(BTreeSet::new())),
        }
    }
}

impl MacCalls {
    /// Replaces the live set. Followers wake only when it differs.
    pub fn publish(&self, live: BTreeSet<CallKey>) {
        self.live.send_if_modified(|current| {
            if *current == live {
                return false;
            }
            *current = live;
            true
        });
    }

    /// A follower that has seen the set as it is now.
    pub fn follow(&self) -> MacCallsFollower {
        MacCallsFollower {
            live: self.live.subscribe(),
        }
    }
}

/// One loop's view of the live set.
pub struct MacCallsFollower {
    live: watch::Receiver<BTreeSet<CallKey>>,
}

/// How a wait on the live set ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceWait {
    /// The deadline came first.
    Due,
    /// A call opened or ended; the presence is the one now.
    Changed(CallPresence),
}

impl MacCallsFollower {
    /// The presence now, which marks the current set seen.
    pub fn presence(&mut self) -> CallPresence {
        if self.live.borrow_and_update().is_empty() {
            CallPresence::NoCall
        } else {
            CallPresence::CallLive
        }
    }

    /// Waits until the set changes. Never returns once the owner is gone, which happens only at
    /// the app's exit, so a `select!` arm on it simply stops firing.
    pub async fn changed(&mut self) -> CallPresence {
        if self.live.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        self.presence()
    }

    /// For a loop on a thread of its own, never an async worker: blocks until `deadline` or
    /// until the set changes.
    pub fn wait_blocking(&mut self, deadline: Instant) -> PresenceWait {
        let wait = deadline.saturating_duration_since(Instant::now());
        // The timeout makes its timer when built, so it is built inside the runtime `block_on`
        // enters: this thread has none of its own.
        let changed = tauri::async_runtime::block_on(async {
            tokio::time::timeout(wait, self.changed()).await
        });
        match changed {
            Ok(presence) => PresenceWait::Changed(presence),
            Err(_elapsed) => PresenceWait::Due,
        }
    }
}
