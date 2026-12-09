//! Reads Slack huddle captions from the Slack desktop app through the OS accessibility API and
//! hands each line to the outbox as one numbered observation. macOS only for now; on other OSes
//! `spawn` starts nothing.
//!
//! The caller stores the `ReaderState` the reader reports and passes it to `spawn` after a
//! restart as a [`Resume`], which names the huddle to continue and whether lifefs records it.
//!
//! A huddle is judged once, when the reader first sees it, against the `slack-huddle` pause
//! (decision 72): one that starts while the source is paused is declined and sends no line for
//! its whole life. A pause never reaches inside a huddle that records. The reader reads the outbox for the huddle's
//! highest seq and the lines it already holds, continues after that seq and skips the lines Slack
//! still shows that the outbox already took.

#[cfg(target_os = "macos")]
mod emitter;
// Only the macOS reader drives the lifecycle and the tracker, so other systems do not build them.
#[cfg(target_os = "macos")]
mod lifecycle;
pub mod line;
#[cfg(target_os = "macos")]
mod mac;
pub mod outbox;
pub mod profile;
pub mod state;
#[cfg(target_os = "macos")]
mod tracker;

use std::path::PathBuf;

use lifefs_core::{CallAdmission, SourcePause};

pub use line::{HuddleEndCause, HuddleHealth};
pub use outbox::{
    Enqueued, LineOutbox, OutboxRefused, OutboxUnreadable, PendingUpload, StoredHuddle,
};
pub use state::{
    BadChannelSecret, CHANNEL_SECRET_LEN, ChannelKeys, HuddleId, InvalidHuddleId, ReaderState,
};

/// Read before each huddle step, so a settings change applies without a restart.
#[derive(Debug, Clone)]
pub struct WatchSettings {
    pub read_captions: bool,
    /// Press Slack's Captions tab when captions are on but the caption panel is hidden. The
    /// reader presses it only for a huddle it records: a Stop or a declined huddle touches
    /// nothing in Slack.
    pub auto_start_captions: bool,
    /// The `slack-huddle` pause, which judges a huddle the reader sees for the first time.
    pub pause: SourcePause,
    /// The huddle the user stopped, which may not be the one open now.
    pub stopped: StoppedHuddle,
}

impl WatchSettings {
    /// What the reader does with this recorded huddle's content.
    #[cfg(target_os = "macos")]
    pub(crate) fn capture_of(&self, huddle_id: &HuddleId) -> Capture {
        match &self.stopped {
            StoppedHuddle::Stopped { huddle_id: stopped } if stopped == huddle_id => {
                Capture::Stopped
            }
            StoppedHuddle::Stopped { .. } | StoppedHuddle::NoStop => Capture::Recording,
        }
    }
}

/// The huddle a tray Stop holds, if any. It lasts until that huddle ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoppedHuddle {
    NoStop,
    Stopped { huddle_id: HuddleId },
}

/// Whether the reader sends a recorded huddle's content. Stopped rows are read but not sent, so
/// a resume does not send what was said meanwhile. Lines with no content (start, end, heartbeat,
/// health) are sent in both states, so the server keeps the call open.
// Only the macOS reader and its tracker read it.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capture {
    Recording,
    /// The user stopped recording this huddle. The change is sent as a `recording_stopped` or
    /// `recording_resumed` line.
    Stopped,
}

/// The huddle to continue after a restart: the last state the app stored, and whether lifefs
/// records the huddle. A declined huddle stays declined after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    pub reader: ReaderState,
    pub admission: CallAdmission,
}

#[derive(Debug, Clone)]
pub struct WatchPaths {
    /// Layout profile files here override the built-in ones.
    pub layout_override_dir: PathBuf,
    /// Keys the cursor's channel key. The caller keeps the secret on this Mac only.
    pub channel_keys: ChannelKeys,
}

/// The window a huddle runs in, as the window server knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HuddleWindow {
    pub pid: i32,
    /// The whole title, "<channel> - <workspace> - Slack".
    pub title: String,
    /// The Core Graphics window id. Video records by this id only, since a conversation popped
    /// out of the main window carries the same title shape.
    pub window_id: u32,
}

/// Whether a started huddle is new or the one a stored `ReaderState` named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleStart {
    New,
    Resumed,
}

/// What the watcher tells the app. Each huddle is named by its id.
#[derive(Debug, Clone)]
pub enum Notice {
    /// The app lacks the Accessibility permission. The watcher showed the system prompt once.
    PermissionMissing,
    PermissionGranted,
    /// A huddle the reader records started, or continues after a restart.
    HuddleStarted {
        huddle_id: HuddleId,
        /// A channel name, or the other people's names in a DM.
        channel: String,
        start: HuddleStart,
    },
    /// A huddle started while `slack-huddle` was paused, or a declined one continues after a
    /// restart. The reader sends none of its lines and no other notice but its end. Store
    /// `reader`, so a restart keeps the huddle declined.
    HuddleDeclined {
        reader: ReaderState,
    },
    /// The huddle content showed in the huddle's window, after the start or after the user
    /// reopened a closed window. It is the only notice that names the window. Video records
    /// this window; it never looks for one by title.
    HuddleWindowFound {
        huddle_id: HuddleId,
        window: HuddleWindow,
    },
    /// The huddle's health changed. Reported once per change.
    Health {
        huddle_id: HuddleId,
        channel: String,
        state: HuddleHealth,
        reason: String,
    },
    /// Caption lines were read or changed since the last report.
    CaptionsRead {
        huddle_id: HuddleId,
        /// Caption rows and overlay lines read in the huddle so far.
        caption_lines: u64,
    },
    /// The outbox took lines. Store this value: it is what `spawn` takes after a restart.
    StateAdvanced(ReaderState),
    /// The huddle window closed and Slack offers no huddle, Slack quit, the Accessibility
    /// permission went away, or reading stopped. Its `ended` line is sent or waiting for the
    /// outbox.
    HuddleEnded {
        huddle_id: HuddleId,
    },
    /// The outbox refused a line. The reader keeps it and tries again. Reported once until the
    /// outbox takes a line.
    OutboxRefused {
        reason: String,
    },
    /// A layout profile file is invalid.
    Problem {
        message: String,
    },
}

/// Starts the watcher on its own thread. It runs until the process exits. `resume` is the huddle
/// the app stored from `StateAdvanced` or `HuddleDeclined`, if one was open when the app stopped.
///
/// # Errors
///
/// Returns the error from starting the thread.
pub fn spawn(
    paths: WatchPaths,
    settings: impl Fn() -> WatchSettings + Send + 'static,
    resume: Option<Resume>,
    outbox: impl LineOutbox + Send + 'static,
    notify: impl FnMut(Notice) + Send + 'static,
) -> std::io::Result<Option<std::thread::JoinHandle<()>>> {
    #[cfg(target_os = "macos")]
    return std::thread::Builder::new()
        .name("huddle-captions".to_owned())
        .spawn(move || mac::run(&paths, &settings, resume, outbox, notify))
        .map(Some);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (paths, settings, resume, outbox, notify);
        tracing::info!("Slack huddle captions are read on macOS only");
        Ok(None)
    }
}
