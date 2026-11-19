//! The state of one running install: stepped, saved to the state file and reported.

use std::{path::PathBuf, sync::Mutex};

use super::{InstallError, InstallProgress, STATE_FILE_STEP_BYTES};
use crate::{
    catalogue::ModelId,
    install_state::{InstallEvent, ModelInstall, step, write_state},
};

/// The one writer of a model's state: it steps the lifecycle, saves it and tells the caller.
pub(super) struct InstallTracker {
    pub(super) dir: PathBuf,
    pub(super) id: ModelId,
    pub(super) states: Mutex<TrackedStates>,
    pub(super) progress: InstallProgress,
}

pub(super) struct TrackedStates {
    pub(super) current: ModelInstall,
    /// The received byte count of the last `Downloading` state written to the state file.
    pub(super) persisted_bytes: u64,
}

impl InstallTracker {
    pub(super) fn apply(&self, event: InstallEvent) -> Result<(), InstallError> {
        let next = {
            let mut states = self.states.lock().map_err(|_| InstallError::Task)?;
            let next = step(&states.current, &event)?;
            let is_due = match next {
                ModelInstall::Downloading { received_bytes, .. } => {
                    received_bytes == 0
                        || received_bytes.saturating_sub(states.persisted_bytes)
                            >= STATE_FILE_STEP_BYTES
                }
                ModelInstall::NotInstalled
                | ModelInstall::Verifying
                | ModelInstall::Installed
                | ModelInstall::Failed { .. }
                | ModelInstall::Cancelled => true,
            };
            if is_due {
                write_state(&self.dir, self.id, next)?;
                if let ModelInstall::Downloading { received_bytes, .. } = next {
                    states.persisted_bytes = received_bytes;
                }
            }
            states.current = next;
            next
        };
        (self.progress)(next);
        Ok(())
    }
}
