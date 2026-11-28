//! The lifecycle of one call's capture helper process, as one enum and a pure `step`.

mod transitions;

use jiff::Timestamp;

use crate::CaptureError;
use crate::restart_backoff::RestartPace;
use CaptureProcess as S;
use transitions::{
    after_asleep, after_idle, after_paused, after_pausing, after_recording, after_restarting,
    after_spawning, after_stopping,
};

/// Where the capture helper of one call stands.
///
/// A helper process runs in `Spawning`, `Recording`, `Asleep`, and in `Pausing` and `Stopping`
/// until the close returns, unless a pause barred its spawn or its spawn failed. Samples reach
/// disk in `Spawning` and `Recording` only. A failure starts an outage, which `Restarting`,
/// `Spawning`, `Recording` and `Asleep` carry until the helper has recorded steadily or the user
/// pauses or stops. A helper that records for less than the steady run and fails again keeps
/// the outage, so a flapping helper reports one outage, not one per run.
///
/// | From | Event | To |
/// |---|---|---|
/// | `Idle` | `StartRequested` | `Spawning { start: Sent, recovery: Fresh }` |
/// | `Spawning`, `Recording` | `SamplesFlowing` | `Recording` |
/// | `Recording` | `RunSteady` | `Recording { recovery: Fresh }` |
/// | `Spawning` | `SegmentStopped` | `Spawning { start: Owed }` |
/// | `Recording`, `Asleep` | `SegmentStopped` | the same state |
/// | `Spawning { start }` | `Slept { segment: NoneOpen }` | `Asleep { start }` |
/// | `Spawning` | `Slept { segment: Closed }` | `Asleep { start: Owed }` |
/// | `Recording` | `Slept { .. }` | `Asleep { start: Owed }` |
/// | `Asleep` | `Slept { .. }` | the same `Asleep` |
/// | `Asleep`, `Spawning`, `Recording` | `Woke` | `Spawning { start: Sent }` |
/// | `Spawning`, `Recording`, `Asleep` | `HelperFailed { .. }` | `Restarting { attempt, outage }` |
/// | `Restarting` | `DeviceChanged` | the same `Restarting` |
/// | `Restarting { outage }` | `RestartDue` | `Spawning { start: Sent, recovery: From(outage) }` |
/// | `Spawning`, `Recording`, `Asleep`, `Restarting` | `PauseRequested` | `Pausing` |
/// | `Paused` | `PauseRequested` | `Paused` |
/// | `Pausing` | `HelperClosed` | `Paused` |
/// | `Paused` | `ResumeRequested` | `Spawning { start: Sent, recovery: Fresh }` |
/// | `Spawning`, `Recording`, `Asleep`, `Paused`, `Restarting` | `StopRequested` | `Stopping` |
/// | `Stopping` | `HelperClosed` | `Idle` |
///
/// `Spawning`, `Recording` and `Asleep` keep their `recovery` unless the row names one. The
/// outage of a failure is `Outage::after`. Every other pair is an error and leaves the state as
/// it was.
/// `wake_start` names whether the caller sends `start` for a `Woke`, and `helper_stop` whether a
/// close sends `stop`. The caller sends `start` with every move into `Spawning`, except a `Woke`
/// whose `wake_start` is `Sent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureProcess {
    /// No helper and no call. The start and the end of every capture.
    Idle,
    /// A helper was told to start a segment and has delivered no sample yet. `Owed` means the
    /// helper ran that `start` and its segment closed before a sample, so it is idle.
    Spawning {
        start: StartCommand,
        recovery: Recovery,
    },
    /// A stem delivered its first buffer into the open segment. `recovery` stays `From` an
    /// outage until the helper has recorded for the steady run.
    Recording { recovery: Recovery },
    /// The Mac sleeps. The helper runs with no segment open and reports the wake. No limit
    /// runs: the clock barely moves while asleep, and a dark wake must not count as a failure.
    Asleep {
        start: StartCommand,
        recovery: Recovery,
    },
    /// The user paused and the helper is being closed.
    Pausing,
    /// The user paused. The helper has exited, so nothing can write.
    Paused,
    /// The helper is being closed for the end of the call.
    Stopping,
    /// The helper failed. The next one starts when the delay of `attempt` has passed, or soon
    /// after a device change. Restarts never end while the call is live.
    Restarting { attempt: u8, outage: Outage },
}

/// Since when the call's audio is down, and whether the owner was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outage {
    /// The quick restarts still run, so the owner was not told.
    Brief { since: Timestamp },
    /// The quick restarts did not bring audio back. The owner is told at the move into it, and
    /// again when a helper has recorded steadily after it.
    Long { since: Timestamp },
}

impl Outage {
    /// The outage after a failure at `at` whose restart has `pace`, from `recovery`, what the
    /// failed helper was recovering from. An outage keeps its start and never gets shorter.
    #[must_use]
    pub(crate) const fn after(recovery: Recovery, pace: RestartPace, at: Timestamp) -> Self {
        match (recovery, pace) {
            (Recovery::Fresh, RestartPace::Quick) => Self::Brief { since: at },
            (Recovery::Fresh, RestartPace::Late) => Self::Long { since: at },
            (Recovery::From(Self::Brief { since }), RestartPace::Quick) => Self::Brief { since },
            (Recovery::From(Self::Brief { since } | Self::Long { since }), RestartPace::Late)
            | (Recovery::From(Self::Long { since }), RestartPace::Quick) => Self::Long { since },
        }
    }
}

/// What a helper that has not recorded steadily yet is recovering from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovery {
    /// Nothing failed since the last steady run: the call started or resumed, or the helper
    /// recorded for the steady run.
    Fresh,
    /// A failed helper left the audio down, and no helper has recorded steadily since.
    From(Outage),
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
    /// The helper has recorded for the steady run (`restart_backoff::STEADY_RUN`), which ends
    /// the outage it recovered from.
    RunSteady,
    /// The Mac is about to sleep and the helper has no segment open.
    Slept { segment: SegmentAtSleep },
    /// The Mac woke. The helper closed any segment the wake found open.
    Woke,
    /// The helper reported its segment closed: before a sleep, or at an unannounced wake.
    SegmentStopped,
    /// The helper exited, hung or never started at `at`. `attempt` counts failures since it
    /// last recorded steadily, from 1, and `pace` is the part of the backoff it reached.
    HelperFailed {
        attempt: u8,
        pace: RestartPace,
        at: Timestamp,
    },
    /// A default device or the device list changed during a restart wait.
    DeviceChanged,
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
            Self::Recording { .. } => "recording",
            Self::Asleep { .. } => "asleep",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Stopping => "stopping",
            Self::Restarting { .. } => "restarting",
        }
    }

    /// Whether a `Woke` in this state needs a new `start`. `Spawning { start: Sent }` sent one the
    /// helper has not run, and `Asleep { start: Sent }` left one waiting in the helper.
    #[must_use]
    pub(crate) const fn wake_start(self) -> StartCommand {
        match self {
            Self::Recording { .. } => StartCommand::Owed,
            Self::Spawning { start, .. } | Self::Asleep { start, .. } => start,
            Self::Idle
            | Self::Pausing
            | Self::Paused
            | Self::Stopping
            | Self::Restarting { .. } => StartCommand::Sent,
        }
    }

    /// Whether closing the helper in this state sends it `stop`. An idle helper with no `start`
    /// to cancel takes `stop` as a bad command, so it only gets its stdin closed.
    #[must_use]
    pub(crate) const fn helper_stop(self) -> HelperStop {
        match self {
            Self::Spawning {
                start: StartCommand::Owed,
                ..
            }
            | Self::Asleep {
                start: StartCommand::Owed,
                ..
            } => HelperStop::Skip,
            Self::Idle
            | Self::Spawning {
                start: StartCommand::Sent,
                ..
            }
            | Self::Recording { .. }
            | Self::Asleep {
                start: StartCommand::Sent,
                ..
            }
            | Self::Pausing
            | Self::Paused
            | Self::Stopping
            | Self::Restarting { .. } => HelperStop::Send,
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
            Self::RunSteady => "run_steady",
            Self::Slept { .. } => "slept",
            Self::Woke => "woke",
            Self::SegmentStopped => "segment_stopped",
            Self::HelperFailed { .. } => "helper_failed",
            Self::DeviceChanged => "device_changed",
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
        S::Spawning { start, recovery } => after_spawning(start, recovery, event),
        S::Recording { recovery } => after_recording(recovery, event),
        S::Asleep { start, recovery } => after_asleep(start, recovery, event),
        S::Pausing => after_pausing(event),
        S::Paused => after_paused(event),
        S::Stopping => after_stopping(event),
        S::Restarting { attempt, outage } => after_restarting(attempt, outage, event),
    };
    next.ok_or_else(|| CaptureError::InvalidTransition {
        state: current.name(),
        event: event.name(),
    })
}
