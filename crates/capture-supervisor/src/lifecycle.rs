//! The lifecycle of one call's capture helper process, as one enum and a pure `step`.

use crate::CaptureError;
use CaptureEvent as E;
use CaptureProcess as S;

/// Where the capture helper of one call stands.
///
/// A helper process runs in `Spawning`, `Recording`, `Asleep`, and in `Pausing` and `Stopping`
/// until the close returns, unless a pause barred its spawn or its spawn failed. Samples reach
/// disk in `Spawning` and `Recording` only.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Idle` | `StartRequested` | `Spawning { start: Sent }` |
/// | `Spawning`, `Recording` | `SamplesFlowing` | `Recording` |
/// | `Spawning` | `SegmentStopped` | `Spawning { start: Owed }` |
/// | `Recording`, `Asleep` | `SegmentStopped` | the same state |
/// | `Spawning { start }` | `Slept { segment: NoneOpen }` | `Asleep { start }` |
/// | `Spawning` | `Slept { segment: Closed }` | `Asleep { start: Owed }` |
/// | `Recording` | `Slept { .. }` | `Asleep { start: Owed }` |
/// | `Asleep` | `Slept { .. }` | the same `Asleep` |
/// | `Asleep`, `Spawning`, `Recording` | `Woke` | `Spawning { start: Sent }` |
/// | `Spawning`, `Recording`, `Asleep` | `HelperFailed { attempt }` | `Restarting { attempt }` |
/// | `Spawning`, `Recording`, `Asleep` | `RestartsExhausted` | `Failed` |
/// | `Restarting` | `RestartDue` | `Spawning { start: Sent }` |
/// | `Spawning`, `Recording`, `Asleep`, `Restarting` | `PauseRequested` | `Pausing` |
/// | `Paused` | `PauseRequested` | `Paused` |
/// | `Pausing` | `HelperClosed` | `Paused` |
/// | `Paused` | `ResumeRequested` | `Spawning { start: Sent }` |
/// | `Spawning`, `Recording`, `Asleep`, `Paused`, `Restarting`, `Failed` | `StopRequested` | `Stopping` |
/// | `Stopping` | `HelperClosed` | `Idle` |
///
/// Every other pair is an error and leaves the state as it was. `wake_start` names whether the
/// caller sends `start` for a `Woke`, and `helper_stop` whether a close sends `stop`. The caller
/// sends `start` with every move into `Spawning`, except a `Woke` whose `wake_start` is `Sent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureProcess {
    /// No helper and no call. The start and the end of every capture.
    Idle,
    /// A helper was told to start a segment and has delivered no sample yet. `Owed` means the
    /// helper ran that `start` and its segment closed before a sample, so it is idle.
    Spawning { start: StartCommand },
    /// A stem delivered its first buffer into the open segment.
    Recording,
    /// The Mac sleeps. The helper runs with no segment open and reports the wake. No limit
    /// runs: the clock barely moves while asleep, and a dark wake must not count as a failure.
    Asleep { start: StartCommand },
    /// The user paused and the helper is being closed.
    Pausing,
    /// The user paused. The helper has exited, so nothing can write.
    Paused,
    /// The helper is being closed for the end of the call.
    Stopping,
    /// The helper failed. The next one starts when the delay of `attempt` has passed.
    Restarting { attempt: u8 },
    /// The helper failed too often. Only a stop leaves this state.
    Failed,
}

/// Whether the helper holds a `start` it has not run yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartCommand {
    /// The helper has no `start` to run. The next segment needs one.
    Owed,
    /// The helper has a `start` it runs at the wake, so a second one would collide with it.
    Sent,
}

/// What the helper had open when it reported the sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentAtSleep {
    /// It closed its open segment first.
    Closed,
    /// No segment was open. A `start` sent before the sleep waits in the helper for the wake.
    NoneOpen,
}

/// What can happen to a capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureEvent {
    /// The call began.
    StartRequested,
    /// The helper reported the first buffer of a stem.
    SamplesFlowing,
    /// The Mac is about to sleep and the helper has no segment open.
    Slept { segment: SegmentAtSleep },
    /// The Mac woke. The helper closed any segment the wake found open.
    Woke,
    /// The helper reported its segment closed: before a sleep, or at an unannounced wake.
    SegmentStopped,
    /// The helper exited, hung or never started. `attempt` counts failures since it last
    /// recorded, from 1.
    HelperFailed { attempt: u8 },
    /// The helper failed more often than the backoff allows.
    RestartsExhausted,
    /// The restart delay passed.
    RestartDue,
    /// The user paused.
    PauseRequested,
    /// The user resumed.
    ResumeRequested,
    /// The call ended.
    StopRequested,
    /// The helper of a pause or a stop has exited or was killed.
    HelperClosed,
}

impl CaptureProcess {
    /// The name in logs.
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Spawning { .. } => "spawning",
            Self::Recording => "recording",
            Self::Asleep { .. } => "asleep",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Stopping => "stopping",
            Self::Restarting { .. } => "restarting",
            Self::Failed => "failed",
        }
    }

    /// Whether a `Woke` in this state needs a new `start`. `Spawning { start: Sent }` sent one the
    /// helper has not run, and `Asleep { start: Sent }` left one waiting in the helper.
    #[must_use]
    pub(crate) const fn wake_start(self) -> StartCommand {
        match self {
            Self::Recording => StartCommand::Owed,
            Self::Spawning { start } | Self::Asleep { start } => start,
            Self::Idle
            | Self::Pausing
            | Self::Paused
            | Self::Stopping
            | Self::Restarting { .. }
            | Self::Failed => StartCommand::Sent,
        }
    }

    /// Whether closing the helper in this state sends it `stop`. An idle helper with no `start`
    /// to cancel takes `stop` as a bad command, so it only gets its stdin closed.
    #[must_use]
    pub(crate) const fn helper_stop(self) -> HelperStop {
        match self {
            Self::Spawning {
                start: StartCommand::Owed,
            }
            | Self::Asleep {
                start: StartCommand::Owed,
            } => HelperStop::Skip,
            Self::Idle
            | Self::Spawning {
                start: StartCommand::Sent,
            }
            | Self::Recording
            | Self::Asleep {
                start: StartCommand::Sent,
            }
            | Self::Pausing
            | Self::Paused
            | Self::Stopping
            | Self::Restarting { .. }
            | Self::Failed => HelperStop::Send,
        }
    }
}

/// Whether a close sends the audio helper `stop` before it closes stdin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperStop {
    /// A segment is open or a `start` waits: `stop` closes or cancels it.
    Send,
    /// The helper is idle.
    Skip,
}

impl CaptureEvent {
    /// The name in logs and errors.
    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::StartRequested => "start_requested",
            Self::SamplesFlowing => "samples_flowing",
            Self::Slept { .. } => "slept",
            Self::Woke => "woke",
            Self::SegmentStopped => "segment_stopped",
            Self::HelperFailed { .. } => "helper_failed",
            Self::RestartsExhausted => "restarts_exhausted",
            Self::RestartDue => "restart_due",
            Self::PauseRequested => "pause_requested",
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
pub(crate) fn step(
    current: CaptureProcess,
    event: CaptureEvent,
) -> Result<CaptureProcess, CaptureError> {
    let next = match current {
        S::Idle => after_idle(event),
        S::Spawning { start } => after_spawning(start, event),
        S::Recording => after_recording(event),
        S::Asleep { start } => after_asleep(start, event),
        S::Pausing => after_pausing(event),
        S::Paused => after_paused(event),
        S::Stopping => after_stopping(event),
        S::Restarting { .. } => after_restarting(event),
        S::Failed => after_failed(event),
    };
    next.ok_or_else(|| CaptureError::InvalidTransition {
        state: current.name(),
        event: event.name(),
    })
}

/// Every move into `Spawning` comes with a `start` the caller sends.
const SPAWNING: CaptureProcess = S::Spawning {
    start: StartCommand::Sent,
};

const fn after_idle(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_spawning(start: StartCommand, event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_recording(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_asleep(start: StartCommand, event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_pausing(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_paused(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_stopping(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_restarting(event: CaptureEvent) -> Option<CaptureProcess> {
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

const fn after_failed(event: CaptureEvent) -> Option<CaptureProcess> {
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
