//! Turns what an open segment does into report lines, and reads the commands and power events
//! that arrive while it records.

use std::sync::mpsc::{Receiver, TryRecvError};

use capture::{CaptureError, PermissionService, PermissionState, PowerEvent, Stem};
use capture_protocol::{
    AUDIO_HEARTBEAT_INTERVAL, AudioCommand, AudioErrorKind, AudioReport, DeviceChangeCause,
};
use stem_writer::SegmentEvent;

use super::HelperInput;
use super::reports::{ReportWriter, ReportedPermissions};
use crate::app_requests::{follow_debug_mode, spawn_recorder_dump};
use crate::record::{DeviceChange, LiveSegment, LoopControl, SegmentObserver, StemStart};

pub(super) struct AudioObserver<'a> {
    pub(super) writer: &'a ReportWriter,
    pub(super) inputs: &'a Receiver<HelperInput>,
    pub(super) permissions: &'a mut ReportedPermissions,
    pub(super) heartbeats_sent: u32,
    pub(super) is_stdin_closed: bool,
}

impl SegmentObserver for AudioObserver<'_> {
    fn stem_started(&mut self, segment: u32, start: &StemStart) -> anyhow::Result<()> {
        self.writer.send(&AudioReport::Recording {
            segment,
            stream: start.stem,
            device: start.device.clone(),
            rate_hz: start.rate_hz,
            first_host_time_ns: start.first_host_time_ns,
            mic_route: start.mic_route.clone(),
        })
    }

    fn segment_events(&mut self, segment: u32, events: Vec<SegmentEvent>) -> anyhow::Result<()> {
        for event in events {
            match event {
                SegmentEvent::Gap { stem, gap } => self.writer.send(&AudioReport::Gap {
                    segment,
                    stream: stem,
                    start_ms: gap.start_ms,
                    start_host_time_ns: gap.start_host_time_ns,
                    length_ms: gap.length_ms,
                    cause: gap.cause,
                })?,
                SegmentEvent::StemStopped { stem, reason } => self
                    .writer
                    .error(AudioErrorKind::StemStopped, format!("{stem}: {reason}"))?,
                SegmentEvent::CheckpointFailed { reason } => self
                    .writer
                    .error(AudioErrorKind::CheckpointFailed, reason)?,
                SegmentEvent::Rotated {
                    from_number,
                    to_number,
                } => self.writer.send(&AudioReport::Rotated {
                    from_segment: from_number,
                    to_segment: to_number,
                })?,
            }
        }
        Ok(())
    }

    fn device_changed(&mut self, segment: u32, change: &DeviceChange) -> anyhow::Result<()> {
        self.writer.send(&AudioReport::DeviceChanged {
            segment,
            stream: change.stem,
            old_device: change.old_device.clone(),
            new_device: change.new_device.clone(),
            rate_hz: change.rate_hz,
            cause: change.cause,
            mic_route: change.mic_route.clone(),
        })
    }

    fn stream_lost(
        &mut self,
        segment: u32,
        stem: Stem,
        cause: DeviceChangeCause,
    ) -> anyhow::Result<()> {
        self.writer.send(&AudioReport::StreamLost {
            segment,
            stream: stem,
            cause,
        })
    }

    fn mic_unavailable(
        &mut self,
        segment: u32,
        old_device: Option<&str>,
        cause: Option<DeviceChangeCause>,
        message: &str,
    ) -> anyhow::Result<()> {
        self.writer.send(&AudioReport::MicUnavailable {
            segment,
            old_device: old_device.map(str::to_owned),
            cause,
            message: message.to_owned(),
        })
    }

    fn permission_checked(
        &mut self,
        service: PermissionService,
        state: PermissionState,
    ) -> anyhow::Result<()> {
        self.permissions.report(self.writer, service, state)
    }

    fn after_drain(&mut self, live: &mut LiveSegment<'_>) -> anyhow::Result<LoopControl> {
        self.send_due_heartbeat(live)?;
        match self.inputs.try_recv() {
            Ok(HelperInput::Command(command)) => self.command_during_segment(command, live),
            Ok(HelperInput::Power(event)) => Ok(power_during_segment(event, live.number())),
            Err(TryRecvError::Empty) => Ok(LoopControl::Continue),
            Ok(HelperInput::StdinClosed) | Err(TryRecvError::Disconnected) => {
                self.is_stdin_closed = true;
                Ok(LoopControl::Stop)
            }
        }
    }

    fn sleep_block_failed(&mut self, error: &CaptureError) -> anyhow::Result<()> {
        self.writer
            .error(AudioErrorKind::PowerAssertionFailed, error.to_string())
    }
}

impl AudioObserver<'_> {
    /// Sends the heartbeat once its second has passed. After a stall the late heartbeats go
    /// one per drain, so none is skipped.
    fn send_due_heartbeat(&mut self, live: &mut LiveSegment<'_>) -> anyhow::Result<()> {
        let index = self.heartbeats_sent.saturating_add(1);
        if live.elapsed() >= AUDIO_HEARTBEAT_INTERVAL.saturating_mul(index) {
            self.heartbeats_sent = index;
            self.writer.send(&AudioReport::Heartbeat {
                segment: live.number(),
                index,
                mic: live.counters(Stem::Mic),
                remote: live.counters(Stem::Remote),
                mic_level: live.level(Stem::Mic),
                remote_level: live.level(Stem::Remote),
            })?;
        }
        Ok(())
    }

    /// Runs a command that arrived while the segment records.
    fn command_during_segment(
        &self,
        command: AudioCommand,
        live: &LiveSegment<'_>,
    ) -> anyhow::Result<LoopControl> {
        match command {
            AudioCommand::Stop => Ok(LoopControl::Stop),
            AudioCommand::Start { segment, .. } => {
                self.writer.error(
                    AudioErrorKind::BadCommand,
                    format!(
                        "start of segment {segment} arrived while segment {} is open",
                        live.number()
                    ),
                )?;
                Ok(LoopControl::Continue)
            }
            AudioCommand::DumpRecorder { path } => {
                spawn_recorder_dump(path);
                Ok(LoopControl::Continue)
            }
            AudioCommand::SetDebug { until } => {
                follow_debug_mode(until.as_deref());
                Ok(LoopControl::Continue)
            }
        }
    }
}

/// How the recording loop answers a power event that arrived while segment `number` records.
fn power_during_segment(event: PowerEvent, number: u32) -> LoopControl {
    match event {
        PowerEvent::WillSleep(ack) => {
            log_sleep_during_segment(number);
            LoopControl::Sleep(ack)
        }
        PowerEvent::Woke => {
            log_unannounced_wake(number);
            LoopControl::Woke
        }
    }
}

fn log_sleep_during_segment(number: u32) {
    tracing::info!(segment.number = number, "power.will_sleep");
}

fn log_unannounced_wake(number: u32) {
    tracing::warn!(segment.number = number, "power.woke_unannounced");
}
