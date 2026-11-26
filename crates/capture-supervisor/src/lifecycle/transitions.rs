//! The rules of `step`, one function per state.

use super::{CaptureEvent, CaptureProcess, Outage, Recovery, SegmentAtSleep, StartCommand};
use CaptureEvent as E;
use CaptureProcess as S;

/// Every move into `Spawning` comes with a `start` the caller sends.
const fn spawning(recovery: Recovery) -> CaptureProcess {
    S::Spawning {
        start: StartCommand::Sent,
        recovery,
    }
}

pub(super) const fn after_idle(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::StartRequested => Some(spawning(Recovery::Fresh)),
        E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => None,
    }
}

/// The rules every state with a live helper shares: `Spawning`, `Recording` and `Asleep`.
/// `recovery` is what the live helper recovers from.
const fn after_helper_alive(recovery: Recovery, event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::Woke => Some(spawning(recovery)),
        E::HelperFailed { attempt, pace, at } => Some(S::Restarting {
            attempt,
            outage: Outage::after(recovery, pace, at),
        }),
        E::PauseRequested => Some(S::Pausing),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::SegmentStopped
        | E::DeviceChanged
        | E::RestartDue
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}

pub(super) const fn after_spawning(
    start: StartCommand,
    recovery: Recovery,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        E::SamplesFlowing => Some(S::Recording { recovery }),
        E::SegmentStopped => Some(S::Spawning {
            start: StartCommand::Owed,
            recovery,
        }),
        E::Slept {
            segment: SegmentAtSleep::NoneOpen,
        } => Some(S::Asleep { start, recovery }),
        E::Slept {
            segment: SegmentAtSleep::Closed,
        } => Some(S::Asleep {
            start: StartCommand::Owed,
            recovery,
        }),
        E::StartRequested
        | E::RunSteady
        | E::Woke
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(recovery, event),
    }
}

pub(super) const fn after_recording(
    recovery: Recovery,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        // The sleep report that follows moves the state.
        E::SamplesFlowing | E::SegmentStopped => Some(S::Recording { recovery }),
        E::RunSteady => Some(S::Recording {
            recovery: Recovery::Fresh,
        }),
        // A sleep proves nothing about the helper, so the outage stays until a steady run.
        E::Slept { .. } => Some(S::Asleep {
            start: StartCommand::Owed,
            recovery,
        }),
        E::StartRequested
        | E::Woke
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(recovery, event),
    }
}

pub(super) const fn after_asleep(
    start: StartCommand,
    recovery: Recovery,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        // A second sleep report, or the stop before it, changes nothing the helper holds.
        E::Slept { .. } | E::SegmentStopped => Some(S::Asleep { start, recovery }),
        E::SamplesFlowing | E::RunSteady => None,
        E::StartRequested
        | E::Woke
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(recovery, event),
    }
}

pub(super) const fn after_pausing(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::HelperClosed => Some(S::Paused),
        E::StartRequested
        | E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested => None,
    }
}

pub(super) const fn after_paused(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        // A pause of a paused call is already done.
        E::PauseRequested => Some(S::Paused),
        E::ResumeRequested => Some(spawning(Recovery::Fresh)),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::HelperClosed => None,
    }
}

pub(super) const fn after_stopping(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::HelperClosed => Some(S::Idle),
        E::StartRequested
        | E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::DeviceChanged
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested => None,
    }
}

pub(super) const fn after_restarting(
    attempt: u8,
    outage: Outage,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        // The caller moves the restart closer; the state stays.
        E::DeviceChanged => Some(S::Restarting { attempt, outage }),
        E::RestartDue => Some(spawning(Recovery::From(outage))),
        E::PauseRequested => Some(S::Pausing),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::RunSteady
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}
