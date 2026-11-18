//! The macOS reader: finds Slack huddle windows through the accessibility API and turns what they
//! show into observations for the tracker.

mod ax;
mod delivery;
mod huddle;
mod tree;
mod watcher;

use std::time::Duration;

use crate::outbox::LineOutbox;
use crate::state::ReaderState;
use crate::{Notice, WatchPaths, WatchSettings};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

pub(crate) fn run(
    paths: &WatchPaths,
    settings: &impl Fn() -> WatchSettings,
    resume: Option<ReaderState>,
    outbox: impl LineOutbox,
    notify: impl FnMut(Notice),
) {
    let mut watcher = watcher::Watcher::new(paths, resume, outbox, notify);
    loop {
        // AppKit hands back autoreleased objects, and this thread has no run loop to drain them.
        objc2::rc::autoreleasepool(|_| watcher.tick(&settings()));
        std::thread::sleep(POLL_INTERVAL);
    }
}
