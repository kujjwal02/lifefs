//! Ends calls that got no line for the idle timeout (`[calls] idle_timeout_ms`, default 5 min): the browser quit, the Mac slept, or
//! the desktop app died without a `call_ended`. A live Meet tab sends a heartbeat each minute, so
//! a silent meeting stays open. `core::call::step` refuses the idle check while the newest line's
//! own time or its receive time is recent, so a backlog upload of old lines does not end the call
//! again. The sweep interval sets only how late an idle end lands.
//!
//! The sweeper also owns the intake clock: since when the server could store lines. Quiet time
//! while the server was down or could not reach Postgres is not the call's quiet time: the
//! extension, the host and the outbox hold lines meanwhile and upload them on recovery. The
//! intake opens at the first sweep that succeeds after the server's start or after a failed
//! sweep, and `step` refuses idle ends for the idle timeout after that. The store classifies a
//! dropped connection and a restarting or recovering Postgres as unreachable; any other failed
//! sweep stops the clock too, because a sweep that could not run is evidence lines could not be
//! stored either. A user's Pause of a source does not stop the clock: a paused tab or huddle keeps
//! its heartbeat (decision 54). An outage shorter than one sweep interval can go unseen; it costs
//! at most one interval of quiet time, far under the idle timeout.
//!
//! A sleeping Mac stops the server with everything else. The monotonic clock stops during sleep
//! and the wall clock does not, so the sweeper compares the two between sweeps: wall time beyond
//! monotonic time is time the server slept. Sleep over one interval is an outage, and the intake
//! opens again from the next sweep. Without it the first sweep after a wake ended every open call
//! before its tab's first heartbeat arrived. A slow sweep moves both clocks alike, so it never
//! reads as sleep.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use lifefs_core::{LineIntake, PipelineVersion};
use tokio::sync::watch;

use crate::call_port::{CallStore, CallStoreError, IdleSweep, IntakeOpen};

pub struct CallSweeper {
    pub calls: Arc<dyn CallStore>,
    pub pipeline_version: PipelineVersion,
    pub interval: Duration,
}

/// The server's own path for lines, as the sweeps last saw it: `Interrupted` after the start or
/// a failed sweep, `OpenSince` the first sweep that succeeded after that, on the database clock.
/// The store narrows it per call by the call's source connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ServerIntake(LineIntake);

impl ServerIntake {
    const fn for_sweep(self) -> IntakeOpen {
        match self.0 {
            LineIntake::Interrupted => IntakeOpen::ThisSweep,
            LineIntake::OpenSince { since } => IntakeOpen::Since(since),
        }
    }

    /// The intake after a sweep. A sweep that failed, for any reason, is a period in which the
    /// server could not run its own idle check, so it cannot vouch that lines could be stored
    /// either: the clock stops, and the next sweep that succeeds opens it again. The cost of a
    /// failure that was not an outage is at most one idle timeout of later idle ends.
    const fn after(self, sweep: &Result<IdleSweep, CallStoreError>) -> Self {
        Self(match (self.0, sweep) {
            (LineIntake::Interrupted, Ok(done)) => LineIntake::OpenSince {
                since: done.swept_at,
            },
            (open @ LineIntake::OpenSince { .. }, Ok(_)) => open,
            (_, Err(_)) => LineIntake::Interrupted,
        })
    }

    /// The intake after the server slept for `slept` (a Mac sleep): it cannot vouch for that
    /// time, so a sleep over one sweep interval stops the clock.
    fn after_sleep(self, slept: Duration, interval: Duration) -> Self {
        if slept > interval {
            Self(LineIntake::Interrupted)
        } else {
            self
        }
    }
}

impl CallSweeper {
    /// Sweeps every `interval` until `shutdown` turns true.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let stopping = async move {
            match shutdown.wait_for(|is_stopping| *is_stopping).await {
                // A dropped sender stops the sweeper too: no shutdown can come after it.
                Ok(_) | Err(_) => {}
            }
        };
        tokio::select! {
            () = stopping => {}
            () = self.sweep_forever() => {}
        }
    }

    async fn sweep_forever(&self) {
        let mut tick = tokio::time::interval(self.interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut intake = ServerIntake(LineIntake::Interrupted);
        let mut last_wall = SystemTime::now();
        let mut last_monotonic = Instant::now();
        loop {
            tick.tick().await;
            let (wall, monotonic) = (SystemTime::now(), Instant::now());
            // A wall clock set back reads as no sleep.
            let wall_elapsed = wall.duration_since(last_wall).unwrap_or_default();
            let slept = wall_elapsed.saturating_sub(monotonic.duration_since(last_monotonic));
            (last_wall, last_monotonic) = (wall, monotonic);
            let woke = intake.after_sleep(slept, self.interval);
            log_intake_change(intake, woke);
            intake = woke;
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

fn log_intake_change(before: ServerIntake, after: ServerIntake) {
    match (before.0, after.0) {
        (LineIntake::Interrupted, LineIntake::OpenSince { .. }) => log_intake_opened(),
        (LineIntake::OpenSince { .. }, LineIntake::Interrupted) => log_intake_interrupted(),
        (LineIntake::Interrupted, LineIntake::Interrupted)
        | (LineIntake::OpenSince { .. }, LineIntake::OpenSince { .. }) => {}
    }
}

fn log_intake_opened() {
    tracing::info!(
        lifecycle.name = "call_intake",
        lifecycle.to = "open",
        "the store answered; idle ends wait the idle timeout from now"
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
