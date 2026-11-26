//! Decision 91: a tab video that waits for a click becomes a click request in the outbox, so
//! the desktop can press the extension's shortcut into this browser. The next state of the
//! capture removes it. The extension's own notification stays as the fallback.

use lifefs_outbox::{Outbox, OutboxError};

use crate::video::{VideoCaptureState, VideoStateFrame};

/// Writes or removes the click request of the frame's session. A failed write is logged and
/// costs only the press: the extension's notification still asks the user.
pub(crate) fn follow_capture_state(outbox: &Outbox, frame: &VideoStateFrame) {
    let written = match frame.state {
        VideoCaptureState::NeedsClick => request_click(outbox, &frame.session_id),
        VideoCaptureState::Capturing | VideoCaptureState::Stopped | VideoCaptureState::Failed => {
            outbox.settle_click(&frame.session_id)
        }
    };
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
