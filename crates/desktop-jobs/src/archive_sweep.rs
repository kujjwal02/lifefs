//! The host's archive sweep: while the queue is idle, every `SWEEP_INTERVAL`, each job that
//! failed in its archive step alone is queued for one more run. From mc
//! `crates/app/src/drive_archive.rs:1-5,27-53` at 9ea7e3a, whose hourly check tried every
//! folder not yet at Drive and lifted a pause for a full Drive or a lost sign-in.
//!
//! The sweep changes no retry limit. A new job still spends 12 passing failures and then
//! fails; the sweep gives a failed job one run an hour, and a passing failure in that run fails
//! it again until the next sweep. `job_transitions::step` decides which failed jobs take
//! `ArchiveSweepDue`; the sweep offers it to every failed job whose state allows it.
//!
//! The run that follows repeats no finished step: each left its record in the call folder, so
//! it costs a folder repair and the archive. With the Drive copy turned off since, the archive
//! step does nothing and the job is done.
//!
//! A call folder with no job needs no sweep: the app's start queues every folder the queue
//! lacks.

use std::time::Duration;

use crate::error::DesktopJobError;
use crate::idle_pass::PassClock;
use crate::job::DesktopJobEvent;
use crate::job_transitions::step;
use crate::queue::DesktopJobQueue;

/// mc's archive check ran once an hour.
const SWEEP_INTERVAL: Duration = Duration::from_hours(1);

/// The host's archive sweep and its clock.
pub(crate) struct ArchiveSweep {
    clock: PassClock,
}

impl ArchiveSweep {
    pub(crate) const fn new() -> Self {
        Self {
            clock: PassClock::every(SWEEP_INTERVAL),
        }
    }

    /// Runs the sweep when `SWEEP_INTERVAL` has passed since the last one.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`. A queue write that fails stops the
    /// host, as every other queue write does.
    pub(crate) fn run_if_due(&mut self, queue: &DesktopJobQueue) -> Result<(), DesktopJobError> {
        if !self.clock.start_if_due() {
            return Ok(());
        }
        let queued_count = queue.requeue_failed_archives()?;
        if queued_count > 0 {
            log_swept(queued_count);
        }
        Ok(())
    }
}

impl DesktopJobQueue {
    /// Queues again every failed job that takes `ArchiveSweepDue`, and returns how many.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub(crate) fn requeue_failed_archives(&self) -> Result<u64, DesktopJobError> {
        let mut queued_count = 0;
        self.for_each_row(|row| {
            // `step` owns the rule; a state that refuses the event is not swept.
            if step(&row.state, DesktopJobEvent::ArchiveSweepDue).is_ok() {
                queued_count += 1;
                Ok(Some(DesktopJobEvent::ArchiveSweepDue))
            } else {
                Ok(None)
            }
        })?;
        Ok(queued_count)
    }
}

fn log_swept(queued_count: u64) {
    tracing::info!(
        job.count = queued_count,
        "the archive sweep queued failed archives again"
    );
}
