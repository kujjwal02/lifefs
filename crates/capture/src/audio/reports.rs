//! Numbers and writes the report lines on stdout, and remembers the permission states already
//! reported.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Context as _;
use capture::{PermissionService, PermissionState};
use capture_protocol::{AudioErrorKind, AudioReport};

/// Numbers and writes report lines. The stdin thread and the recording loop share it.
#[derive(Clone)]
pub(super) struct ReportWriter {
    next_seq: Arc<Mutex<u64>>,
}

impl ReportWriter {
    pub(super) fn new() -> Self {
        Self {
            next_seq: Arc::new(Mutex::new(1)),
        }
    }

    pub(super) fn send(&self, report: &AudioReport) -> anyhow::Result<()> {
        // The lock spans the write, so lines leave in seq order.
        let mut next_seq = self.next_seq.lock().unwrap_or_else(PoisonError::into_inner);
        let line = capture_protocol::encode(*next_seq, report)?;
        *next_seq += 1;
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}").context("write a report to stdout")?;
        stdout.flush().context("flush stdout")?;
        Ok(())
    }

    pub(super) fn error(&self, kind: AudioErrorKind, message: String) -> anyhow::Result<()> {
        tracing::error!(error.kind = %kind, exception.message = message, "audio.error");
        self.send(&AudioReport::Error { kind, message })
    }
}

/// Permission states this process reported, so a check that finds nothing new stays quiet.
#[derive(Default)]
pub(super) struct ReportedPermissions {
    states: HashMap<PermissionService, PermissionState>,
}

impl ReportedPermissions {
    pub(super) fn report(
        &mut self,
        writer: &ReportWriter,
        service: PermissionService,
        state: PermissionState,
    ) -> anyhow::Result<()> {
        if self.states.insert(service, state) == Some(state) {
            return Ok(());
        }
        writer.send(&AudioReport::Permission { service, state })
    }
}
