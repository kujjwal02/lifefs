//! The helper process of one call as a pause sees it: a pause must be able to kill the helper
//! without waiting for the call's thread.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::helper::HelperProcess;

/// The process a pause must end. `Supervisor::pause` reads it when the call thread does not
/// answer, so the kill does not wait for that thread.
pub(crate) enum HelperSlot {
    Empty,
    Running(HelperProcess),
    /// A pause killed the helper and its request still waits in the call thread's queue. No
    /// helper may spawn until the thread has handled that pause.
    Barred,
}

/// The slot of one call, shared by its thread and the supervisor.
#[derive(Clone)]
pub(crate) struct SharedHelperSlot(Arc<Mutex<HelperSlot>>);

impl SharedHelperSlot {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(HelperSlot::Empty)))
    }

    pub(crate) fn slot(&self) -> MutexGuard<'_, HelperSlot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Kills the running helper and bars the next one. When this returns no process of the
    /// call writes to its folder.
    pub(crate) fn kill_and_bar(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Running(process) => process.kill(),
            HelperSlot::Empty | HelperSlot::Barred => {}
        }
        *slot = HelperSlot::Barred;
    }

    /// The helper is gone. A bar stays until the pause that set it is handled.
    pub(crate) fn note_helper_gone(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Running(_) => *slot = HelperSlot::Empty,
            HelperSlot::Empty | HelperSlot::Barred => {}
        }
    }

    /// The call thread handled a pause, so a later resume may spawn.
    pub(crate) fn lift_bar(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Barred => *slot = HelperSlot::Empty,
            HelperSlot::Empty | HelperSlot::Running(_) => {}
        }
    }
}
