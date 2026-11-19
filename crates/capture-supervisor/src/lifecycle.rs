//! The lifecycle of one call's capture helper process, as one enum and a pure `step`.

use crate::CaptureError;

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
    use CaptureEvent as E;
    use CaptureProcess as S;
    let next = match (current, event) {
        (S::Idle, E::StartRequested)
        | (S::Spawning | S::Recording, E::Slept | E::Woke)
        | (S::Restarting { .. }, E::RestartDue)
        | (S::Paused, E::ResumeRequested) => S::Spawning,
        (S::Spawning | S::Recording, E::SamplesFlowing) => S::Recording,
        (S::Spawning | S::Recording, E::HelperFailed { attempt }) => {
            S::Restarting { attempt: *attempt }
        }
        (S::Spawning | S::Recording, E::RestartsExhausted) => S::Failed,
        (S::Spawning | S::Recording | S::Restarting { .. }, E::HelperClosedForPause) => S::Paused,
        (
            S::Spawning | S::Recording | S::Paused | S::Restarting { .. } | S::Failed,
            E::StopRequested,
        ) => S::Stopping,
        (S::Stopping, E::HelperClosed) => S::Idle,
        (
            S::Idle,
            E::SamplesFlowing
            | E::Slept
            | E::Woke
            | E::HelperFailed { .. }
            | E::RestartsExhausted
            | E::RestartDue
            | E::HelperClosedForPause
            | E::ResumeRequested
            | E::StopRequested
            | E::HelperClosed,
        )
        | (
            S::Spawning | S::Recording,
            E::StartRequested | E::RestartDue | E::ResumeRequested | E::HelperClosed,
        )
        | (
            S::Paused,
            E::StartRequested
            | E::SamplesFlowing
            | E::Slept
            | E::Woke
            | E::HelperFailed { .. }
            | E::RestartsExhausted
            | E::RestartDue
            | E::HelperClosedForPause
            | E::HelperClosed,
        )
        | (
            S::Stopping,
            E::StartRequested
            | E::SamplesFlowing
            | E::Slept
            | E::Woke
            | E::HelperFailed { .. }
            | E::RestartsExhausted
            | E::RestartDue
            | E::HelperClosedForPause
            | E::ResumeRequested
            | E::StopRequested,
        )
        | (
            S::Restarting { .. },
            E::StartRequested
            | E::SamplesFlowing
            | E::Slept
            | E::Woke
            | E::HelperFailed { .. }
            | E::RestartsExhausted
            | E::ResumeRequested
            | E::HelperClosed,
        )
        | (
            S::Failed,
            E::StartRequested
            | E::SamplesFlowing
            | E::Slept
            | E::Woke
            | E::HelperFailed { .. }
            | E::RestartsExhausted
            | E::RestartDue
            | E::HelperClosedForPause
            | E::ResumeRequested
            | E::HelperClosed,
        ) => {
            return Err(CaptureError::InvalidTransition {
                state: current.name(),
                event: event.name(),
            });
        }
    };
    Ok(next)
}
