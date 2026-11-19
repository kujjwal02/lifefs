//! What a recording loop tells the outside: the observer trait, the facts it reports, and why
//! a segment ended.

use capture::{CaptureError, PermissionService, PermissionState, SleepAck, Stem};
use capture_protocol::{DeviceChangeCause, MicRoute};
use stem_writer::SegmentEvent;

use super::LiveSegment;

/// Why a segment ended early. Each step names its own failure, so the helper can report a
/// closed kind.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SegmentError {
    #[error("could not start the segment: {0:#}")]
    Start(anyhow::Error),
    #[error("could not open the devices: {0:#}")]
    Open(anyhow::Error),
    #[error("could not write the segment: {0:#}")]
    Write(anyhow::Error),
    #[error("could not close the segment: {0:#}")]
    Close(anyhow::Error),
    /// The observer could not report, so no one hears this process any more.
    #[error("could not report: {0:#}")]
    Report(anyhow::Error),
    /// The tap needed more rebuilds than one episode allows.
    #[error(
        "the system audio tap needed a rebuild after {rebuilds} rebuilds in one episode ({cause})"
    )]
    RebuildLimit {
        rebuilds: u32,
        cause: DeviceChangeCause,
    },
}

/// What the observer wants after a drain step.
pub(crate) enum LoopControl {
    Continue,
    Stop,
    /// Close the segment, then let the Mac sleep.
    Sleep(SleepAck),
    /// The Mac woke while the segment was open: a sleep this process did not hold. Close the
    /// segment, since host time hid the sleep and the devices may have reset.
    Woke,
}

/// Why a segment closed without an error.
pub(crate) enum SegmentEnd {
    Stopped,
    /// For a sleep. Allow it once the close is reported.
    Sleep(SleepAck),
    Woke,
}

/// A stem moved to another device inside the segment.
pub(crate) struct DeviceChange {
    pub stem: Stem,
    /// `None` when the stem had no device before.
    pub old_device: Option<String>,
    pub new_device: String,
    pub rate_hz: u32,
    pub cause: DeviceChangeCause,
    /// Why the mic rule chose the new input. `None` for the tap.
    pub mic_route: Option<MicRoute>,
}

/// A stem's first buffer in the segment.
pub(crate) struct StemStart {
    pub stem: Stem,
    pub device: String,
    pub rate_hz: u32,
    pub first_host_time_ns: u64,
    /// Why the mic rule chose the input. `None` for the tap.
    pub mic_route: Option<MicRoute>,
}

/// What a recording loop tells the outside, and when it stops.
pub(crate) trait SegmentObserver {
    fn stem_started(&mut self, segment: u32, start: &StemStart) -> anyhow::Result<()>;
    fn segment_events(&mut self, segment: u32, events: Vec<SegmentEvent>) -> anyhow::Result<()>;
    fn device_changed(&mut self, segment: u32, change: &DeviceChange) -> anyhow::Result<()>;
    /// A stream stopped delivering and the loop starts to replace it. Sent once per loss.
    fn stream_lost(
        &mut self,
        segment: u32,
        stem: Stem,
        cause: DeviceChangeCause,
    ) -> anyhow::Result<()>;
    /// The mic is lost, or the segment started, with no safe input left. The mic stem records a
    /// gap until a later `device_changed`. `cause` is `None` at the segment's start.
    fn mic_unavailable(
        &mut self,
        segment: u32,
        old_device: Option<&str>,
        cause: Option<DeviceChangeCause>,
        message: &str,
    ) -> anyhow::Result<()>;
    fn permission_checked(
        &mut self,
        service: PermissionService,
        state: PermissionState,
    ) -> anyhow::Result<()>;
    /// Runs after each drain step and says whether to go on.
    fn after_drain(&mut self, live: &mut LiveSegment<'_>) -> anyhow::Result<LoopControl>;
    /// Idle sleep could not be held off. The segment records anyway.
    fn sleep_block_failed(&mut self, error: &CaptureError) -> anyhow::Result<()>;
}
