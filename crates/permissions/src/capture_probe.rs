//! The system-audio request: a one-second run of the capture helper's `probe` subcommand.
//! macOS has no request API for process taps; the first tap shows the prompt.

use crate::{Error, SystemAudioProbe, status::PermissionState};
use async_trait::async_trait;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Mutex, PoisonError},
    time::Duration,
};

/// The probe's own run is one second; the rest is time for the user to answer the macOS prompt.
const PROBE_DEADLINE: Duration = Duration::from_secs(120);

/// Runs `<helper> probe --seconds 1 --out <temp folder>` and keeps the last answer.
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
        // The probe writes its two WAV files here. The folder is private (0700) and is removed
        // when this function returns, on every path.
        let stems_folder = tempfile::tempdir().map_err(|_| Error::Native)?;
        let run = tokio::process::Command::new(&self.helper)
            .arg("probe")
            .args(["--seconds", "1", "--out"])
            .arg(stems_folder.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(PROBE_DEADLINE, run)
            .await
            .map_err(|_| Error::Native)?
            .map_err(|_| Error::Native)?;
        if !output.status.success() {
            return Err(Error::Native);
        }
        let state = summary_state(&output.stdout).ok_or(Error::Native)?;
        *self
            .last_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = state;
        Ok(state)
    }
}

/// The probe's last line is its summary, one JSON object. `remote` is the system-audio stem:
/// an object when the tap opened, null when macOS refused it.
#[must_use]
pub fn summary_state(stdout: &[u8]) -> Option<PermissionState> {
    let summary_line = stdout
        .split(|byte| *byte == b'\n')
        .rev()
        .find(|line| !line.iter().all(u8::is_ascii_whitespace))?;
    let summary: serde_json::Value = serde_json::from_slice(summary_line).ok()?;
    let remote_stem = summary.as_object()?.get("remote")?;
    Some(if remote_stem.is_object() {
        PermissionState::Granted
    } else {
        PermissionState::Denied
    })
}
