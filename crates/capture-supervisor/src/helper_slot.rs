//! The helper processes of one call as a pause sees them: a pause must be able to kill the audio
//! and the video helper without waiting for the call's thread.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::helper::{Helper, HelperProcess};

/// Which helper of the call a process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperRole {
    Audio,
    Video,
}

impl HelperRole {
    /// The helper's subcommand for this role, which also names it in metric points.
    #[must_use]
    pub fn subcommand(self) -> &'static str {
        match self {
            Self::Audio => "record",
            Self::Video => "video",
        }
    }
}

/// One role's process as the slot knows it.
#[derive(Clone)]
enum RoleProcess {
    Absent,
    Running(HelperProcess),
}

/// Names one pause request, so a late kill can tell whether the call thread already handled it.
/// Ids grow with each pause of the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PauseId(u64);

/// The processes a pause must end. `Supervisor::pause` reads them when the call thread does not
/// answer, so the kill does not wait for that thread.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Open` | `Spawned { role }` | `Open` with the role `Running` |
/// | `Open` | `Gone { role }` | `Open` with the role `Absent` |
/// | `Open` | `PauseKilled { pause }` | `Barred { pause }` |
/// | `Barred { p }` | `PauseKilled { pause }` | `Barred` with the later of the two |
/// | `Barred { p }` | `PauseHandled { pause }`, `pause >= p` | `Open` with both `Absent` |
/// | `Barred { p }` | `PauseHandled { pause }`, `pause < p` | the same `Barred` |
/// | `Barred` | `Spawned`, `Gone` | the same `Barred` |
/// | `Open` | `PauseHandled` | the same `Open` |
///
/// `spawn` refuses to start a process in `Barred`, so `Barred` never gets a `Spawned`.
/// `kill_and_bar` sends no `PauseKilled` for a pause the thread already handled.
#[derive(Clone)]
enum HelperSlot {
    Open {
        audio: RoleProcess,
        video: RoleProcess,
    },
    /// A pause killed the helpers and its request still waits in the call thread's queue. No
    /// helper may spawn until the thread has handled that pause.
    Barred { pause: PauseId },
}

enum SlotEvent {
    Spawned {
        role: HelperRole,
        process: HelperProcess,
    },
    Gone {
        role: HelperRole,
    },
    PauseKilled {
        pause: PauseId,
    },
    PauseHandled {
        pause: PauseId,
    },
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
        (HelperSlot::Open { .. }, SlotEvent::PauseKilled { pause }) => HelperSlot::Barred { pause },
        (HelperSlot::Barred { pause: barred }, SlotEvent::PauseKilled { pause }) => {
            HelperSlot::Barred {
                pause: barred.max(pause),
            }
        }
        (HelperSlot::Barred { pause: barred }, SlotEvent::PauseHandled { pause }) => {
            if pause >= barred {
                HelperSlot::Open {
                    audio: RoleProcess::Absent,
                    video: RoleProcess::Absent,
                }
            } else {
                HelperSlot::Barred { pause: barred }
            }
        }
        (
            barred @ HelperSlot::Barred { .. },
            SlotEvent::Spawned { .. } | SlotEvent::Gone { .. },
        )
        | (barred @ HelperSlot::Open { .. }, SlotEvent::PauseHandled { .. }) => barred,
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

/// The slot and the latest pause the call thread handled, behind one lock, so a kill and a
/// handled pause cannot interleave.
struct SlotBook {
    slot: HelperSlot,
    handled: Option<PauseId>,
}

/// The slot of one call, shared by its thread and the supervisor.
#[derive(Clone)]
pub(crate) struct SharedHelperSlot {
    book: Arc<Mutex<SlotBook>>,
    issued_pauses: Arc<AtomicU64>,
}

impl SharedHelperSlot {
    pub(crate) fn new() -> Self {
        Self {
            book: Arc::new(Mutex::new(SlotBook {
                slot: HelperSlot::Open {
                    audio: RoleProcess::Absent,
                    video: RoleProcess::Absent,
                },
                handled: None,
            })),
            issued_pauses: Arc::new(AtomicU64::new(0)),
        }
    }

    /// A fresh id for the next pause request of the call.
    pub(crate) fn next_pause(&self) -> PauseId {
        PauseId(self.issued_pauses.fetch_add(1, Ordering::Relaxed))
    }

    fn book(&self) -> MutexGuard<'_, SlotBook> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut book = self.book();
        match &book.slot {
            HelperSlot::Barred { .. } => return SlotSpawn::Barred,
            HelperSlot::Open { .. } => {}
        }
        match spawn() {
            Ok(helper) => {
                let process = helper.process();
                Self::apply(&mut book.slot, SlotEvent::Spawned { role, process });
                SlotSpawn::Spawned(helper)
            }
            Err(error) => SlotSpawn::Failed(error),
        }
    }

    /// Kills every running helper and bars the next one until the thread handles `pause`. When
    /// this returns no process of the call writes to its folder. A pause the thread already
    /// handled changes nothing: its close is done, and a later resume may own the processes.
    pub(crate) fn kill_and_bar(&self, pause: PauseId) {
        let mut book = self.book();
        if book.handled.is_some_and(|handled| handled >= pause) {
            return;
        }
        let running = match &book.slot {
            HelperSlot::Open { audio, video } => [audio.clone(), video.clone()],
            HelperSlot::Barred { .. } => [RoleProcess::Absent, RoleProcess::Absent],
        };
        Self::apply(&mut book.slot, SlotEvent::PauseKilled { pause });
        // The bar is set, so no spawn races the kill. The wait for each exit runs unlocked, so a
        // process stuck in the kernel does not hold up the call thread's spawns and closes.
        drop(book);
        for process in running {
            match process {
                RoleProcess::Running(process) => process.kill(),
                RoleProcess::Absent => {}
            }
        }
        tracing::warn!("capture helpers killed: the call thread did not take a pause");
    }

    /// The role's helper is gone. A bar stays until the pause that set it is handled.
    pub(crate) fn note_gone(&self, role: HelperRole) {
        Self::apply(&mut self.book().slot, SlotEvent::Gone { role });
    }

    /// The call thread handled `pause`, so a later resume may spawn.
    pub(crate) fn note_pause_handled(&self, pause: PauseId) {
        let mut book = self.book();
        book.handled = Some(book.handled.map_or(pause, |handled| handled.max(pause)));
        Self::apply(&mut book.slot, SlotEvent::PauseHandled { pause });
    }
}
