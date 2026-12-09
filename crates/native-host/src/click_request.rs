//! Decision 91: a tab video that waits for a click becomes a click request in the outbox, so
//! the desktop can press the extension's shortcut into this browser. The next state of the
//! capture removes it, and so does the end of the port. The extension's own notification stays as
//! the fallback.
//!
//! A press goes into the user's browser, so the host writes a request only for a session this port
//! holds and the host judged `Record`. A `needs_click` that comes before the session's judgement
//! waits here until the judgement.

use std::collections::HashSet;

use lifefs_core::CallAdmission;
use lifefs_outbox::{Outbox, OutboxError};

use crate::event::check_session_id;
use crate::video::{VideoCaptureState, VideoStateFrame};

/// Sessions whose `needs_click` waits for its judgement. A real tab has one capture at a time,
/// so a few cover a reconnect's replay; more are a fault and are dropped.
const MAX_AWAITING_JUDGEMENT: usize = 4;

/// The click requests of one port.
#[derive(Default)]
pub(crate) struct ClickRequests {
    /// Sessions this port wrote a request for and has not settled.
    requested: HashSet<String>,
    /// Sessions whose capture waits for a click but whose judgement had not reached the outbox.
    awaiting_judgement: HashSet<String>,
}

impl ClickRequests {
    /// Writes or removes the click request of the frame's session. A failed write is logged and
    /// costs only the press: the extension's notification still asks the user.
    pub(crate) fn follow_capture_state(
        &mut self,
        outbox: &Outbox,
        held_sessions: &[String],
        frame: &VideoStateFrame,
    ) {
        let session_id = frame.session_id.as_str();
        if check_session_id(session_id).is_err() {
            return;
        }
        // The port's own sessions only: another Chrome profile's host owns its sessions' requests.
        let is_held = held_sessions.iter().any(|held| held == session_id);
        let written = match frame.state {
            VideoCaptureState::NeedsClick => {
                self.request_when_recorded(outbox, session_id, is_held)
            }
            VideoCaptureState::Capturing
            | VideoCaptureState::Stopped
            | VideoCaptureState::Failed => {
                self.awaiting_judgement.remove(session_id);
                if is_held || self.requested.contains(session_id) {
                    self.settle(outbox, session_id)
                } else {
                    Ok(())
                }
            }
        };
        log_failed_write(written);
    }

    /// The host stored an event of a `Record` session. A `needs_click` that came before the
    /// judgement becomes its request now.
    pub(crate) fn note_recorded(&mut self, outbox: &Outbox, session_id: &str) {
        if self.awaiting_judgement.remove(session_id) {
            log_failed_write(self.request(outbox, session_id));
        }
    }

    /// Removes every request of the port's sessions. The port closed, so no `capturing` or
    /// `stopped` of those captures reaches this host, and a request left behind would be pressed
    /// for a wait the user may have answered. A wait that goes on is repeated after the reconnect.
    pub(crate) fn settle_all(&mut self, outbox: &Outbox, held_sessions: &[String]) {
        let sessions: HashSet<String> = self
            .requested
            .drain()
            .chain(held_sessions.iter().cloned())
            .collect();
        self.awaiting_judgement.clear();
        for session_id in sessions {
            log_failed_write(outbox.settle_click(&session_id));
        }
    }

    /// Requests a press for a held session judged `Record`. A session not held yet, or not judged
    /// yet, waits for its first stored event, which `note_recorded` sees.
    fn request_when_recorded(
        &mut self,
        outbox: &Outbox,
        session_id: &str,
        is_held: bool,
    ) -> Result<(), OutboxError> {
        let judgement = if is_held {
            outbox.session_judgement(session_id)?
        } else {
            None
        };
        match judgement {
            Some(CallAdmission::Record) => self.request(outbox, session_id),
            Some(CallAdmission::Decline) => Ok(()),
            None => {
                if self.awaiting_judgement.len() < MAX_AWAITING_JUDGEMENT {
                    self.awaiting_judgement.insert(session_id.to_owned());
                }
                Ok(())
            }
        }
    }

    fn request(&mut self, outbox: &Outbox, session_id: &str) -> Result<(), OutboxError> {
        request_click(outbox, session_id)?;
        self.requested.insert(session_id.to_owned());
        Ok(())
    }

    fn settle(&mut self, outbox: &Outbox, session_id: &str) -> Result<(), OutboxError> {
        self.requested.remove(session_id);
        outbox.settle_click(session_id)
    }
}

fn log_failed_write(written: Result<(), OutboxError>) {
    if let Err(error) = written {
        tracing::warn!(
            error.kind = "native_host.click_request_failed",
            exception.message = %error,
            "the click request for a tab video was not written"
        );
    }
}

/// Asks for a press into the browser that started this host. On macOS Chrome starts the host
/// itself, so it is the parent. The desktop presses only into a pid whose app is a Chromium
/// browser.
#[cfg(target_os = "macos")]
fn request_click(outbox: &Outbox, session_id: &str) -> Result<(), OutboxError> {
    outbox.request_click(session_id, std::os::unix::process::parent_id())
}

/// Only the macOS desktop has a presser, so elsewhere a request would have no reader.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the macOS body writes to the outbox and can fail; both share one caller"
)]
fn request_click(_outbox: &Outbox, _session_id: &str) -> Result<(), OutboxError> {
    Ok(())
}
