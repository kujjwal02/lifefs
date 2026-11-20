//! Reads Slack huddle captions from the Slack desktop app through the OS accessibility API and
//! hands each line to the outbox as one numbered observation. macOS only for now; on other OSes
//! `spawn` starts nothing.
//!
//! The caller stores the `ReaderState` the reader reports and passes it to `spawn` after a
//! restart, which names the huddle to continue. The reader reads the outbox for the huddle's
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

pub use line::{HuddleEndCause, HuddleHealth};
pub use outbox::{
    Enqueued, LineOutbox, OutboxRefused, OutboxUnreadable, PendingUpload, StoredHuddle,
};
pub use state::{BadChannelSecret, CHANNEL_SECRET_LEN, ChannelKeys, HuddleId, ReaderState};

/// Read before each huddle step, so a settings change applies without a restart.
#[derive(Debug, Clone)]
pub struct WatchSettings {
    pub read_captions: bool,
    /// Press Slack's Captions tab when captions are on but the caption panel is hidden. The
    /// reader presses it only for a huddle it records: a pause or a Stop touches nothing in Slack.
    pub auto_start_captions: bool,
    /// Whether the `slack-huddle` source records or is paused.
    pub source: SourceCapture,
    /// The huddle the user stopped, which may not be the one open now.
    pub stopped: StoppedHuddle,
}

impl WatchSettings {
    /// What the reader does with this huddle's content. A Stop outranks a pause, since it sends
    /// its own line when it ends.
    #[cfg(target_os = "macos")]
    pub(crate) fn capture_of(&self, huddle_id: &HuddleId) -> Capture {
        let is_stopped = match &self.stopped {
            StoppedHuddle::Stopped { huddle_id: stopped } => stopped == huddle_id,
            StoppedHuddle::NoStop => false,
        };
        match (is_stopped, self.source) {
            (true, SourceCapture::Recording | SourceCapture::Paused) => Capture::Stopped,
            (false, SourceCapture::Paused) => Capture::Paused,
            (false, SourceCapture::Recording) => Capture::Recording,
        }
    }

    #[cfg(target_os = "macos")]
    fn presses_captions_of(&self, huddle_id: &HuddleId) -> bool {
        self.auto_start_captions && self.capture_of(huddle_id) == Capture::Recording
    }
}

/// Whether the user paused the `slack-huddle` source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceCapture {
    Recording,
    Paused,
}

/// The huddle a tray Stop holds, if any. It lasts until that huddle ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoppedHuddle {
    NoStop,
    Stopped { huddle_id: HuddleId },
}

/// Whether the reader sends the huddle's content. Stopped and paused rows are read but not sent,
/// so a resume does not send what was said meanwhile. Lines with no content (start, end,
/// heartbeat, health) are sent in every state, so the server keeps the call open (decision 54).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capture {
    Recording,
    /// The user stopped recording this huddle. The change is sent as a `recording_stopped` or
    /// `recording_resumed` line.
    Stopped,
    /// The user paused the `slack-huddle` source. The server reads the pause from the source's
    /// switch, so the change sends no line.
    Paused,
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
    /// `None` until the huddle content shows in the window, since a conversation popped out of
    /// the main window looks the same before it. `None` too when the private lookup fails.
    pub window_id: Option<u32>,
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
    HuddleStarted {
        huddle_id: HuddleId,
        /// A channel name, or the other people's names in a DM.
        channel: String,
        start: HuddleStart,
        /// The huddle window, so video records that window and no other.
        window: HuddleWindow,
    },
    /// The huddle content showed in the huddle's window, after the start or after the user
    /// reopened a closed window. Video records this window; it never looks for one by title.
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
    /// The huddle window closed and Slack offers no huddle, or reading stopped. Its `ended` line
    /// is sent or waiting for the outbox.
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

/// Starts the watcher on its own thread. It runs until the process exits. `resume` is the last
/// `StateAdvanced` value the app stored, if a huddle was open when the app stopped.
///
/// # Errors
///
/// Returns the error from starting the thread.
pub fn spawn(
    paths: WatchPaths,
    settings: impl Fn() -> WatchSettings + Send + 'static,
    resume: Option<ReaderState>,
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
