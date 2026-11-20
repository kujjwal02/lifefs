//! The state of one running install: stepped, saved to the state file and reported.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{InstallError, InstallProgress, STATE_FILE_STEP_BYTES};
use crate::{
    catalogue::ModelId,
    install_state::{InstallEvent, ModelInstall, read_state, step, write_state},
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
    /// The tracker of an install starting now, from the state the last install left.
    pub(super) fn start(root: &Path, id: ModelId, progress: InstallProgress) -> Arc<Self> {
        Arc::new(Self {
            dir: root.to_path_buf(),
            id,
            states: Mutex::new(TrackedStates {
                current: match read_state(root, id) {
                    ModelInstall::Installed | ModelInstall::NotInstalled => {
                        ModelInstall::NotInstalled
                    }
                    unfinished @ (ModelInstall::Downloading { .. }
                    | ModelInstall::Verifying
                    | ModelInstall::Failed { .. }
                    | ModelInstall::Cancelled) => unfinished,
                },
                persisted_bytes: 0,
            }),
            progress,
        })
    }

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
