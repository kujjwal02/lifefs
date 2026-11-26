//! The host's archive passes, run while the queue is idle.
//!
//! The sweep: every `SWEEP_INTERVAL`, each job that failed in its archive step alone is queued
//! for one more run. From mc `crates/app/src/drive_archive.rs:1-5,27-53` at 9ea7e3a, whose hourly
//! check tried every folder not yet at Drive and lifted a pause for a full Drive or a lost
//! sign-in.
//!
//! The copy check: every `COPY_CHECK_INTERVAL`, while a job waits for a Drive copy (a call done
//! with the copy off, or a job failed for Drive consent), the host asks the server for a new
//! upload's Drive token. A token means the copy is on and its keeper signed in with Drive access,
//! so each such job takes `DriveCopyReady` and runs again. mc swept after the settings window
//! turned the archive on and after a Drive sign-in (`drive_archive.rs:30-33`); in lifefs both
//! happen on the server, which the host reaches only by asking. The token itself is dropped.
//!
//! Neither pass changes a retry limit. A new job still spends 12 passing failures and then
//! fails; the sweep gives a failed job one run an hour, and a passing failure in that run fails
//! it again until the next sweep. `job_transitions::step` decides which jobs take each event;
//! the passes offer it to every job.
//!
//! The run that follows repeats no finished step: each left its record in the call folder, so
//! it costs a folder repair and the archive. With the Drive copy turned off since, the archive
//! step does nothing and the job is done.
//!
//! A call folder with no job needs no sweep: the app's start queues every folder the queue
//! lacks.

use std::time::Duration;

use crate::drive_grant::{DriveAccess, DriveGrantClient, DrivePurpose};
use crate::error::DesktopJobError;
use crate::idle_pass::PassClock;
use crate::job::DesktopJobEvent;
use crate::job_transitions::step;
use crate::queue::DesktopJobQueue;
use crate::queue_read::ListedState;

/// mc's archive check ran once an hour.
const SWEEP_INTERVAL: Duration = Duration::from_hours(1);

/// A Drive copy turned on, or a sign-in, reaches the waiting calls within this. Each check is
/// one request to the server, and only while a job waits; with the copy off the server reads
/// one setting and calls no Google endpoint.
const COPY_CHECK_INTERVAL: Duration = Duration::from_mins(5);

/// The host's archive passes and their clocks.
pub(crate) struct ArchiveSweep {
    sweep_clock: PassClock,
    copy_check_clock: PassClock,
}

impl ArchiveSweep {
    pub(crate) const fn new() -> Self {
        Self {
            sweep_clock: PassClock::every(SWEEP_INTERVAL),
            copy_check_clock: PassClock::every(COPY_CHECK_INTERVAL),
        }
    }

    /// Runs each pass whose interval has passed since its last run.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`. A queue write that fails stops the
    /// host, as every other queue write does. A server that does not answer is no error: the
    /// next check asks again.
    pub(crate) fn run_if_due(
        &mut self,
        queue: &DesktopJobQueue,
        grants: &DriveGrantClient,
    ) -> Result<(), DesktopJobError> {
        if self.sweep_clock.start_if_due() {
            let queued_count = queue.queue_each_taking(DesktopJobEvent::ArchiveSweepDue)?;
            if queued_count > 0 {
                log_swept(queued_count);
            }
        }
        if self.copy_check_clock.start_if_due()
            && queue.has_job_taking(DesktopJobEvent::DriveCopyReady)?
            && is_drive_copy_ready(grants)
        {
            let queued_count = queue.queue_each_taking(DesktopJobEvent::DriveCopyReady)?;
            if queued_count > 0 {
                log_copy_ready(queued_count);
            }
        }
        Ok(())
    }
}

impl DesktopJobQueue {
    /// Applies `event` to every job whose state takes it, and returns how many.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub(crate) fn queue_each_taking(&self, event: DesktopJobEvent) -> Result<u64, DesktopJobError> {
        let mut queued_count = 0;
        self.for_each_row(|row| {
            // `step` owns the rule; a state that refuses the event is left as it is.
            if step(&row.state, event).is_ok() {
                queued_count += 1;
                Ok(Some(event))
            } else {
                Ok(None)
            }
        })?;
        Ok(queued_count)
    }

    /// Whether any job's state takes `event`. A row a newer build wrote takes none.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    fn has_job_taking(&self, event: DesktopJobEvent) -> Result<bool, DesktopJobError> {
        Ok(self.list_jobs()?.iter().any(|job| match &job.state {
            ListedState::Readable(state) => step(state, event).is_ok(),
            ListedState::Unreadable => false,
        }))
    }
}

/// Whether the server gives a new upload a Drive token now.
fn is_drive_copy_ready(grants: &DriveGrantClient) -> bool {
    // The host is a sync process; the archive step builds its runtime the same way.
    let asked = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(DesktopJobError::ArchiveRuntime)
        .and_then(|runtime| runtime.block_on(grants.drive(&DrivePurpose::NewUpload)));
    match asked {
        Ok(DriveAccess::Granted(_)) => true,
        Ok(
            DriveAccess::CopyOff | DriveAccess::KeeperChanged | DriveAccess::NeedsConsent { .. },
        ) => false,
        Err(error) => {
            log_copy_check_failed(&error);
            false
        }
    }
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_swept(queued_count: u64) {
    tracing::info!(
        job.count = queued_count,
        "the archive sweep queued failed archives again"
    );
}

fn log_copy_ready(queued_count: u64) {
    tracing::info!(
        job.count = queued_count,
        "the Drive copy is ready; calls that waited for it are queued again"
    );
}

fn log_copy_check_failed(error: &DesktopJobError) {
    tracing::debug!(
        error.kind = error.kind(),
        "the Drive copy check did not reach the server; the next check asks again"
    );
}
