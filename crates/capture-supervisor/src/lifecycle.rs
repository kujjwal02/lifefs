//! The lifecycle of one call's capture helper process, as one enum and a pure `step`.

use crate::CaptureError;
use CaptureEvent as E;
use CaptureProcess as S;

/// Where the capture helper of one call stands.
///
/// A helper process exists only in `Spawning` and `Recording`. No sample reaches disk in any
/// other state.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Idle` | `StartRequested` | `Spawning` |
/// | `Spawning`, `Recording` | `SamplesFlowing` | `Recording` |
/// | `Spawning`, `Recording` | `Slept` | `Spawning` |
/// | `Spawning`, `Recording` | `Woke` | `Spawning` |
/// | `Spawning`, `Recording` | `HelperFailed { attempt }` | `Restarting { attempt }` |
/// | `Spawning`, `Recording` | `RestartsExhausted` | `Failed` |
/// | `Restarting` | `RestartDue` | `Spawning` |
/// | `Spawning`, `Recording`, `Restarting` | `HelperClosedForPause` | `Paused` |
/// | `Paused` | `ResumeRequested` | `Spawning` |
/// | `Spawning`, `Recording`, `Paused`, `Restarting`, `Failed` | `StopRequested` | `Stopping` |
/// | `Stopping` | `HelperClosed` | `Idle` |
///
/// Every other pair is an error and leaves the state as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureProcess {
    /// No helper and no call. The start and the end of every capture.
    Idle,
    /// A helper was told to start a segment and has delivered no sample yet.
    Spawning,
    /// A stem delivered its first buffer into the open segment.
    Recording,
    /// The user paused. The helper has exited, so nothing can write.
    Paused,
    /// The helper is being closed for the end of the call.
    Stopping,
    /// The helper failed. The next one starts when the delay of `attempt` has passed.
    Restarting { attempt: u8 },
    /// The helper failed too often. Only a stop leaves this state.
    Failed,
}

/// What can happen to a capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureEvent {
    /// The call began.
    StartRequested,
    /// The helper reported the first buffer of a stem.
    SamplesFlowing,
    /// The Mac is about to sleep and the helper closed its segment.
    Slept,
    /// The Mac woke and the helper was told to start the next segment.
    Woke,
    /// The helper exited, hung or never started. `attempt` counts failures since it last
    /// recorded, from 1.
    HelperFailed { attempt: u8 },
    /// The helper failed more often than the backoff allows.
    RestartsExhausted,
    /// The restart delay passed.
    RestartDue,
    /// The user paused and the helper has exited or was killed.
    HelperClosedForPause,
    /// The user resumed.
    ResumeRequested,
    /// The call ended.
    StopRequested,
    /// The helper has exited or was killed after a stop.
    HelperClosed,
}

impl CaptureProcess {
    /// The name in logs.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Spawning => "spawning",
            Self::Recording => "recording",
            Self::Paused => "paused",
            Self::Stopping => "stopping",
            Self::Restarting { .. } => "restarting",
            Self::Failed => "failed",
        }
    }
}

impl CaptureEvent {
    /// The name in logs and errors.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::StartRequested => "start_requested",
            Self::SamplesFlowing => "samples_flowing",
            Self::Slept => "slept",
            Self::Woke => "woke",
            Self::HelperFailed { .. } => "helper_failed",
            Self::RestartsExhausted => "restarts_exhausted",
            Self::RestartDue => "restart_due",
            Self::HelperClosedForPause => "helper_closed_for_pause",
            Self::ResumeRequested => "resume_requested",
            Self::StopRequested => "stop_requested",
            Self::HelperClosed => "helper_closed",
        }
    }
}

/// The state after `event`. Pure: the caller does the work the transition names.
///
/// # Errors
///
/// Returns `InvalidTransition` when the state has no rule for the event.
pub fn step(
    current: &CaptureProcess,
    event: &CaptureEvent,
) -> Result<CaptureProcess, CaptureError> {
    let next = match current {
        CaptureProcess::Idle => after_idle(*event),
        CaptureProcess::Spawning | CaptureProcess::Recording => after_helper_running(*event),
        CaptureProcess::Paused => after_paused(*event),
        CaptureProcess::Stopping => after_stopping(*event),
        CaptureProcess::Restarting { .. } => after_restarting(*event),
        CaptureProcess::Failed => after_failed(*event),
    };
    next.ok_or_else(|| CaptureError::InvalidTransition {
        state: current.name(),
        event: event.name(),
    })
}

const fn after_idle(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::StartRequested => Some(S::Spawning),
        E::SamplesFlowing
        | E::Slept
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::HelperClosedForPause
        | E::ResumeRequested
        | E::StopRequested
        | E::HelperClosed => None,
    }
}

/// From `Spawning` or `Recording`, the two states that have a helper.
const fn after_helper_running(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::Slept | E::Woke => Some(S::Spawning),
        E::SamplesFlowing => Some(S::Recording),
        E::HelperFailed { attempt } => Some(S::Restarting { attempt }),
        E::RestartsExhausted => Some(S::Failed),
        E::HelperClosedForPause => Some(S::Paused),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested | E::RestartDue | E::ResumeRequested | E::HelperClosed => None,
    }
}

const fn after_paused(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::ResumeRequested => Some(S::Spawning),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::HelperClosedForPause
        | E::HelperClosed => None,
    }
}

const fn after_stopping(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::HelperClosed => Some(S::Idle),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::HelperClosedForPause
        | E::ResumeRequested
        | E::StopRequested => None,
    }
}

const fn after_restarting(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::RestartDue => Some(S::Spawning),
        E::HelperClosedForPause => Some(S::Paused),
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}

const fn after_failed(event: CaptureEvent) -> Option<CaptureProcess> {
    match event {
        E::StopRequested => Some(S::Stopping),
        E::StartRequested
        | E::SamplesFlowing
        | E::Slept
        | E::Woke
        | E::HelperFailed { .. }
        | E::RestartsExhausted
        | E::RestartDue
        | E::HelperClosedForPause
        | E::ResumeRequested
        | E::HelperClosed => None,
    }
}
