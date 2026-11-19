//! Ends calls that got no line for `IDLE_CALL_END` (5 min): the browser quit, the Mac slept, or
//! the desktop app died without a `call_ended`. A live Meet tab sends a heartbeat each minute, so
//! a silent meeting stays open. `core::call::step` refuses the idle check while the newest line's
//! own time or its receive time is recent, so a backlog upload of old lines does not end the call
//! again. The sweep interval sets only how late an idle end lands.
//!
//! The sweeper also owns the intake clock: since when the server could store lines. Quiet time
//! while the server was down or could not reach Postgres is not the call's quiet time: the
//! extension, the host and the outbox hold lines meanwhile and upload them on recovery. The
//! intake opens at the first sweep that succeeds after the server's start or after a failed
//! sweep, and `step` refuses idle ends for `IDLE_CALL_END` after that. The store classifies a
//! dropped connection and a restarting or recovering Postgres as unreachable; any other failed
//! sweep stops the clock too, because a sweep that could not run is evidence lines could not be
//! stored either. An outage shorter than one sweep interval can go unseen; it costs at most one interval
//! of quiet time, far under the 5 min limit.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::PipelineVersion;
use tokio::sync::watch;

use crate::call_port::{CallStore, CallStoreError, IdleSweep, IntakeOpen};

pub struct CallSweeper {
    pub calls: Arc<dyn CallStore>,
    pub pipeline_version: PipelineVersion,
    pub interval: Duration,
}

/// Whether the server could store lines, as the sweeps last saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Intake {
    /// The server just started, or the last sweep failed.
    Interrupted,
    /// Sweeps have reached the store since this time, on the database clock.
    OpenSince(Timestamp),
}

impl Intake {
    const fn for_sweep(self) -> IntakeOpen {
        match self {
            Intake::Interrupted => IntakeOpen::ThisSweep,
            Intake::OpenSince(since) => IntakeOpen::Since(since),
        }
    }

    /// The intake after a sweep. A sweep that failed, for any reason, is a period in which the
    /// server could not run its own idle check, so it cannot vouch that lines could be stored
    /// either: the clock stops, and the next sweep that succeeds opens it again. The cost of a
    /// failure that was not an outage is at most `IDLE_CALL_END` of later idle ends.
    const fn after(self, sweep: &Result<IdleSweep, CallStoreError>) -> Self {
        match (self, sweep) {
            (Intake::Interrupted, Ok(done)) => Intake::OpenSince(done.swept_at),
            (Intake::OpenSince(since), Ok(_)) => Intake::OpenSince(since),
            (_, Err(_)) => Intake::Interrupted,
        }
    }
}

impl CallSweeper {
    /// Sweeps every `interval` until `shutdown` turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let stopping = async move {
            let _stopped = shutdown.wait_for(|is_stopping| *is_stopping).await;
        };
        tokio::select! {
            () = stopping => {}
            () = self.sweep_forever() => {}
        }
    }

    async fn sweep_forever(&self) {
        let mut tick = tokio::time::interval(self.interval);
        let mut intake = Intake::Interrupted;
        loop {
            tick.tick().await;
            let sweep = self
                .calls
                .end_idle_calls(&self.pipeline_version, intake.for_sweep())
                .await;
            let next = intake.after(&sweep);
            log_intake_change(intake, next);
            intake = next;
            match sweep {
                Ok(IdleSweep { ended_count: 0, .. }) => {}
                Ok(IdleSweep { ended_count, .. }) => log_ended(ended_count),
                // The next tick tries again.
                Err(error) => log_sweep_failed(error),
            }
        }
    }
}

fn log_intake_change(before: Intake, after: Intake) {
    match (before, after) {
        (Intake::Interrupted, Intake::OpenSince(_)) => log_intake_opened(),
        (Intake::OpenSince(_), Intake::Interrupted) => log_intake_interrupted(),
        (Intake::Interrupted, Intake::Interrupted)
        | (Intake::OpenSince(_), Intake::OpenSince(_)) => {}
    }
}

fn log_intake_opened() {
    tracing::info!(
        lifecycle.name = "call_intake",
        lifecycle.to = "open",
        "the store answered; idle ends wait 5 min from now"
    );
}

fn log_intake_interrupted() {
    tracing::warn!(
        lifecycle.name = "call_intake",
        lifecycle.to = "interrupted",
        "an idle sweep failed; idle time stops counting"
    );
}

fn log_ended(count: u64) {
    tracing::info!(
        call.count = count,
        lifecycle.name = "call",
        lifecycle.to = "ended",
        "idle calls ended"
    );
}

fn log_sweep_failed(error: CallStoreError) {
    tracing::warn!(error.kind = error.kind(), "idle call sweep failed");
}
