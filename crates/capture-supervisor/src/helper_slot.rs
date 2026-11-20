//! The helper processes of one call as a pause sees them: a pause must be able to kill the audio
//! and the video helper without waiting for the call's thread.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::helper::{Helper, HelperProcess};

/// Which helper of the call a process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperRole {
    Audio,
    Video,
}

/// One role's process as the slot knows it.
#[derive(Clone)]
enum RoleProcess {
    Absent,
    Running(HelperProcess),
}

/// The processes a pause must end. `Supervisor::pause` reads them when the call thread does not
/// answer, so the kill does not wait for that thread.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Open` | `Spawned { role }` | `Open` with the role `Running` |
/// | `Open` | `Gone { role }` | `Open` with the role `Absent` |
/// | any | `PauseKilled` | `Barred` |
/// | `Barred` | `PauseHandled` | `Open` with both `Absent` |
/// | `Barred` | `Spawned`, `Gone` | `Barred` |
/// | `Open` | `PauseHandled` | the same `Open` |
///
/// `spawn` refuses to start a process in `Barred`, so `Barred` never gets a `Spawned`.
#[derive(Clone)]
enum HelperSlot {
    Open {
        audio: RoleProcess,
        video: RoleProcess,
    },
    /// A pause killed the helpers and its request still waits in the call thread's queue. No
    /// helper may spawn until the thread has handled that pause.
    Barred,
}

enum SlotEvent {
    Spawned {
        role: HelperRole,
        process: HelperProcess,
    },
    Gone {
        role: HelperRole,
    },
    PauseKilled,
    PauseHandled,
}

/// The slot after `event`. Pure: `kill_and_bar` kills the processes of the slot before it.
fn slot_step(slot: HelperSlot, event: SlotEvent) -> HelperSlot {
    match (slot, event) {
        (HelperSlot::Open { audio, video }, SlotEvent::Spawned { role, process }) => {
            with_role(audio, video, role, RoleProcess::Running(process))
        }
        (HelperSlot::Open { audio, video }, SlotEvent::Gone { role }) => {
            with_role(audio, video, role, RoleProcess::Absent)
        }
        (HelperSlot::Open { .. } | HelperSlot::Barred, SlotEvent::PauseKilled)
        | (HelperSlot::Barred, SlotEvent::Spawned { .. } | SlotEvent::Gone { .. }) => {
            HelperSlot::Barred
        }
        (HelperSlot::Barred, SlotEvent::PauseHandled) => HelperSlot::Open {
            audio: RoleProcess::Absent,
            video: RoleProcess::Absent,
        },
        (open @ HelperSlot::Open { .. }, SlotEvent::PauseHandled) => open,
    }
}

fn with_role(
    audio: RoleProcess,
    video: RoleProcess,
    role: HelperRole,
    process: RoleProcess,
) -> HelperSlot {
    match role {
        HelperRole::Audio => HelperSlot::Open {
            audio: process,
            video,
        },
        HelperRole::Video => HelperSlot::Open {
            audio,
            video: process,
        },
    }
}

/// What `SharedHelperSlot::spawn` did.
pub(crate) enum SlotSpawn {
    Spawned(Helper),
    Failed(std::io::Error),
    /// A pause killed the call's helpers and waits to be handled. Nothing was spawned.
    Barred,
}

/// The slot of one call, shared by its thread and the supervisor.
#[derive(Clone)]
pub(crate) struct SharedHelperSlot(Arc<Mutex<HelperSlot>>);

impl SharedHelperSlot {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(HelperSlot::Open {
            audio: RoleProcess::Absent,
            video: RoleProcess::Absent,
        })))
    }

    fn slot(&self) -> MutexGuard<'_, HelperSlot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(slot: &mut HelperSlot, event: SlotEvent) {
        *slot = slot_step(slot.clone(), event);
    }

    /// Runs `spawn` unless a pause bars it, and records the process. The lock is held over the
    /// spawn, so a pause either bars this spawn or finds its process.
    pub(crate) fn spawn(
        &self,
        role: HelperRole,
        spawn: impl FnOnce() -> std::io::Result<Helper>,
    ) -> SlotSpawn {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Barred => return SlotSpawn::Barred,
            HelperSlot::Open { .. } => {}
        }
        match spawn() {
            Ok(helper) => {
                let process = helper.process();
                Self::apply(&mut slot, SlotEvent::Spawned { role, process });
                SlotSpawn::Spawned(helper)
            }
            Err(error) => SlotSpawn::Failed(error),
        }
    }

    /// Kills every running helper and bars the next one. When this returns no process of the
    /// call writes to its folder.
    pub(crate) fn kill_and_bar(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Open { audio, video } => {
                for process in [audio, video] {
                    match process {
                        RoleProcess::Running(process) => process.kill(),
                        RoleProcess::Absent => {}
                    }
                }
            }
            HelperSlot::Barred => {}
        }
        Self::apply(&mut slot, SlotEvent::PauseKilled);
    }

    /// The role's helper is gone. A bar stays until the pause that set it is handled.
    pub(crate) fn note_gone(&self, role: HelperRole) {
        Self::apply(&mut self.slot(), SlotEvent::Gone { role });
    }

    /// The call thread handled a pause, so a later resume may spawn.
    pub(crate) fn lift_bar(&self) {
        Self::apply(&mut self.slot(), SlotEvent::PauseHandled);
    }
}
