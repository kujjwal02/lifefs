//! The rules of `step`, one function per state.

use super::{CaptureEvent, CaptureProcess, SegmentAtSleep, StartCommand};
use CaptureEvent as E;
use CaptureProcess as S;

/// Every move into `Spawning` comes with a `start` the caller sends.
const SPAWNING: CaptureProcess = S::Spawning {
    start: StartCommand::Sent,
};

pub(super) const fn after_idle(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::StartRequested => Some(SPAWNING),
        E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => None,
    }
}

/// The rules every state with a live helper shares: `Spawning`, `Recording` and `Asleep`.
const fn after_helper_alive(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::Woke => Some(SPAWNING),
        E::HelperFailed { attempt } => Some(S::Restarting { attempt }),
        E::RestartsExhausted => Some(S::Failed),
        E::PauseRequested => Some(S::Pausing),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::SegmentStopped
        | E::RestartDue
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}

pub(super) const fn after_spawning(
    start: StartCommand,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        E::SamplesFlowing => Some(S::Recording),
        E::SegmentStopped => Some(S::Spawning {
            start: StartCommand::Owed,
        }),
        E::Slept {
            segment: SegmentAtSleep::NoneOpen,
        } => Some(S::Asleep { start }),
        E::Slept {
            segment: SegmentAtSleep::Closed,
        } => Some(S::Asleep {
            start: StartCommand::Owed,
        }),
        E::StartRequested
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(event),
    }
}

pub(super) const fn after_recording(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        // The sleep report that follows moves the state.
        E::SamplesFlowing | E::SegmentStopped => Some(S::Recording),
        E::Slept { .. } => Some(S::Asleep {
            start: StartCommand::Owed,
        }),
        E::StartRequested
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(event),
    }
}

pub(super) const fn after_asleep(
    start: StartCommand,
    event: CaptureEvent,
) -> Option<CaptureProcess> {
    match event {
        // A second sleep report, or the stop before it, changes nothing the helper holds.
        E::Slept { .. } | E::SegmentStopped => Some(S::Asleep { start }),
        E::SamplesFlowing => None,
        E::StartRequested
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => after_helper_alive(event),
    }
}

pub(super) const fn after_pausing(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::HelperClosed => Some(S::Paused),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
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
        E::ResumeRequested => Some(SPAWNING),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::HelperClosed => None,
    }
}

pub(super) const fn after_stopping(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::HelperClosed => Some(S::Idle),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::StopRequested => None,
    }
}

pub(super) const fn after_restarting(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::RestartDue => Some(SPAWNING),
        E::PauseRequested => Some(S::Pausing),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}

pub(super) const fn after_failed(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept { .. }
        | E::Woke
        | E::SegmentStopped
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::PauseRequested
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}
