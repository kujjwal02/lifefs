//! The system-audio request: a run of the capture helper's `request-system-audio` subcommand.
//! macOS has no request API for process taps; the first tap shows the prompt. The subcommand opens
//! the tap alone, with no mic and no file.

use crate::{Error, SystemAudioProbe, status::PermissionState};
use async_trait::async_trait;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Mutex, PoisonError},
    time::Duration,
};

/// The tap stays open one second. The rest is room for a slow helper start.
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);

/// Runs `<helper> request-system-audio --seconds 1` and keeps the last answer.
pub struct CaptureProbe {
    helper: PathBuf,
    last_answer: Mutex<PermissionState>,
}

impl CaptureProbe {
    /// `helper` is the path of the `lifefs-capture` binary. Nothing runs until a request.
    #[must_use]
    pub const fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            last_answer: Mutex::new(PermissionState::Unknown),
        }
    }
}

#[async_trait]
impl SystemAudioProbe for CaptureProbe {
    async fn status(&self) -> Result<PermissionState, Error> {
        Ok(*self
            .last_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
    }

    async fn request(&self) -> Result<PermissionState, Error> {
        let run = tokio::process::Command::new(&self.helper)
            .args(["request-system-audio", "--seconds", "1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(REQUEST_DEADLINE, run)
            .await
            .map_err(|_| Error::Native)?
            .map_err(|_| Error::Native)?;
        if !output.status.success() {
            return Err(Error::Native);
        }
        let state = request_state(&output.stdout).ok_or(Error::Native)?;
        *self
            .last_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = state;
        Ok(state)
    }
}

/// The subcommand prints one JSON line, `{"state":"granted"}`, in the helper's own state type.
/// A restricted record cannot be granted by the user, so it reads `Denied`.
fn request_state(stdout: &[u8]) -> Option<PermissionState> {
    #[derive(serde::Deserialize)]
    struct RequestLine {
        state: stem_timing::PermissionState,
    }
    let line = stdout
        .split(|byte| *byte == b'\n')
        .rev()
        .find(|line| !line.iter().all(u8::is_ascii_whitespace))?;
    let request_line: RequestLine = serde_json::from_slice(line).ok()?;
    Some(match request_line.state {
        stem_timing::PermissionState::Granted => PermissionState::Granted,
        stem_timing::PermissionState::Denied | stem_timing::PermissionState::Restricted => {
            PermissionState::Denied
        }
        stem_timing::PermissionState::NotDetermined => PermissionState::NotDetermined,
        stem_timing::PermissionState::Unknown => PermissionState::Unknown,
    })
}
