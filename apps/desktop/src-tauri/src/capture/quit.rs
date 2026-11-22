//! The app's quit: a helper must not outlive the app, and a stopped call gets its job before the
//! process exits. A stop can take 12 s, so the captures stop at once, each on its own thread, and
//! the main thread is not blocked while they do.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_core::CallKey;

use super::{CaptureDriver, Driven, DrivenCalls};

/// Where the quit stands when the app asks to exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitProgress {
    /// A thread is stopping the captures. It calls `exit` when they are stopped, so the app
    /// must not exit yet.
    Stopping,
    /// No capture runs. The app may exit now.
    Done,
}

/// A call the supervisor holds a capture for, with its folder when the driver knows it.
type HeldCall = (CallKey, Option<PathBuf>);

impl CaptureDriver {
    /// Starts the quit. With captures running, a thread stops them all, queues their jobs and
    /// then calls `exit`; the caller keeps the app open meanwhile. A second call while that
    /// thread runs returns `Stopping` again.
    pub fn begin_quit(self: &Arc<Self>, exit: impl FnOnce() + Send + 'static) -> QuitProgress {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let held = match std::mem::replace(&mut *driven, Driven::Closing) {
            Driven::Driving(driving) => held_calls(*driving),
            Driven::Closing => return QuitProgress::Stopping,
            Driven::Closed => {
                *driven = Driven::Closed;
                return QuitProgress::Done;
            }
        };
        if held.is_empty() {
            *driven = Driven::Closed;
            return QuitProgress::Done;
        }
        drop(driven);
        // Shared, so the calls are still here to stop when the thread cannot start.
        let handed_over = Arc::new(Mutex::new(held));
        let quitter = Arc::clone(self);
        let for_thread = Arc::clone(&handed_over);
        let quit_thread = std::thread::Builder::new()
            .name("capture-quit".to_owned())
            .spawn(move || {
                quitter.stop_held(take(&for_thread));
                quitter.mark_closed();
                exit();
            });
        if quit_thread.is_ok() {
            return QuitProgress::Stopping;
        }
        crate::log::error(
            "capture.quit_thread_failed",
            "could not start the quit's stop thread; stopping captures on the main thread",
        );
        self.stop_held(take(&handed_over));
        self.mark_closed();
        QuitProgress::Done
    }

    /// For `RunEvent::Exit`: stops, on this thread, every capture a quit did not reach.
    pub fn stop_all(&self) {
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let held = match std::mem::replace(&mut *driven, Driven::Closing) {
            Driven::Driving(driving) => held_calls(*driving),
            Driven::Closing => return,
            Driven::Closed => {
                *driven = Driven::Closed;
                return;
            }
        };
        drop(driven);
        self.stop_held(held);
        self.mark_closed();
    }

    /// Stops every held call at once and queues each stopped folder's job. The reports of these
    /// stops may not be read before the process exits, so the jobs are queued here; the queue
    /// ignores a folder it already has.
    fn stop_held(&self, held: Vec<HeldCall>) {
        std::thread::scope(|scope| {
            for (call_key, folder) in held {
                let stop = move || self.stop_at_quit(call_key, folder);
                let spawned = std::thread::Builder::new()
                    .name("capture-stop".to_owned())
                    .spawn_scoped(scope, stop.clone());
                if spawned.is_err() {
                    stop();
                }
            }
        });
    }

    fn stop_at_quit(&self, call_key: CallKey, folder: Option<PathBuf>) {
        if self.supervisor.stop(&call_key).is_err() {
            crate::log::error(
                "capture.stop_at_quit_failed",
                "could not stop a call's audio at quit",
            );
            return;
        }
        if let Some(folder) = folder {
            self.enqueue_if_audio(call_key, folder);
        }
    }

    fn mark_closed(&self) {
        *self.driven.lock().unwrap_or_else(PoisonError::into_inner) = Driven::Closed;
    }
}

fn held_calls(driving: DrivenCalls) -> Vec<HeldCall> {
    let DrivenCalls {
        calls, mut folders, ..
    } = driving;
    calls
        .into_iter()
        .filter(|(_, audio)| audio.holds_capture())
        .map(|(call_key, _)| {
            let folder = folders.remove(&call_key);
            (call_key, folder)
        })
        .collect()
}

fn take(handed_over: &Mutex<Vec<HeldCall>>) -> Vec<HeldCall> {
    std::mem::take(&mut *handed_over.lock().unwrap_or_else(PoisonError::into_inner))
}
