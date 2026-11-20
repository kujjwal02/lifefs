//! The CLI's `record`: segments for a fixed length of awake time, with a JSON line per
//! status, device change, permission check and power event.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use capture::{CaptureError, MicMoment, PermissionService, PermissionState, PowerEvent, Stem};
use capture_protocol::DeviceChangeCause;
use serde::Serialize;
use stem_writer::SegmentEvent;

use super::feeds::RecordStem;
use super::stem_lines::{StemLine, StemSummary};
use super::{
    DeviceChange, FinishedSegment, LiveSegment, LoopControl, SegmentEnd, SegmentObserver,
    SegmentRequest, StemStart, record_segment, watch_devices_and_power,
};
use crate::{LineKind, MicChoice};

/// The `call_id` of a `record` run given none.
const MANUAL_CALL_ID: &str = "manual-record";

/// The CLI's `record`: one segment for a fixed length, with status lines.
pub(crate) struct RecordRequest {
    pub folder: PathBuf,
    pub segment: Option<u32>,
    pub call_id: Option<String>,
    pub platform: lifefs_core::Platform,
    pub length: Duration,
    pub mic: MicChoice,
}

#[derive(Serialize)]
struct StatusLine {
    kind: LineKind,
    elapsed_s: f64,
    segment: u32,
    mic: Option<StemLine>,
    remote: Option<StemLine>,
}

#[derive(Serialize)]
struct SummaryLine {
    kind: LineKind,
    elapsed_s: f64,
    folder: String,
    segment: u32,
    mic: Option<StemSummary>,
    remote: Option<StemSummary>,
}

fn print_line(line: &impl Serialize) -> anyhow::Result<()> {
    writeln!(std::io::stdout(), "{}", serde_json::to_string(line)?)?;
    Ok(())
}

/// The CLI's observer: one status line per second until the run's end, a line per device
/// change and permission check, and power events from the sleep watch.
struct StatusPrinter {
    /// The run ends here, counted in awake time: `Instant` stops while the Mac sleeps.
    ends_at: Instant,
    next_status: Duration,
    power: mpsc::Receiver<PowerEvent>,
}

#[derive(Serialize)]
struct DeviceLine<'a> {
    kind: LineKind,
    segment: u32,
    stem: Stem,
    old_device: Option<&'a str>,
    new_device: &'a str,
    rate_hz: u32,
    cause: DeviceChangeCause,
}

#[derive(Serialize)]
struct StreamLostLine {
    kind: LineKind,
    segment: u32,
    stem: Stem,
    cause: DeviceChangeCause,
}

#[derive(Serialize)]
struct MicUnavailableLine<'a> {
    kind: LineKind,
    segment: u32,
    old_device: Option<&'a str>,
    cause: Option<DeviceChangeCause>,
    message: &'a str,
}

#[derive(Serialize)]
struct PermissionLine {
    kind: LineKind,
    service: PermissionService,
    state: PermissionState,
}

#[derive(Serialize)]
struct PowerLine {
    kind: LineKind,
    /// The segment the sleep closed.
    segment: Option<u32>,
}

impl StatusPrinter {
    /// Waits until the Mac wakes. Another sleep before that is allowed at once, since no
    /// segment is open. False when the power watch is gone.
    fn wait_for_wake(&self) -> bool {
        loop {
            match self.power.recv() {
                Ok(PowerEvent::Woke) => return true,
                Ok(PowerEvent::WillSleep(ack)) => ack.allow(),
                Err(mpsc::RecvError) => return false,
            }
        }
    }
}

impl SegmentObserver for StatusPrinter {
    fn stem_started(&mut self, _segment: u32, _start: &StemStart) -> anyhow::Result<()> {
        Ok(())
    }

    fn segment_events(&mut self, _segment: u32, events: Vec<SegmentEvent>) -> anyhow::Result<()> {
        for event in events {
            print_line(&event)?;
        }
        Ok(())
    }

    fn device_changed(&mut self, segment: u32, change: &DeviceChange) -> anyhow::Result<()> {
        print_line(&DeviceLine {
            kind: LineKind::DeviceChanged,
            segment,
            stem: change.stem,
            old_device: change.old_device.as_deref(),
            new_device: &change.new_device,
            rate_hz: change.rate_hz,
            cause: change.cause,
        })
    }

    fn stream_lost(
        &mut self,
        segment: u32,
        stem: Stem,
        cause: DeviceChangeCause,
    ) -> anyhow::Result<()> {
        print_line(&StreamLostLine {
            kind: LineKind::StreamLost,
            segment,
            stem,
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
        print_line(&MicUnavailableLine {
            kind: LineKind::MicUnavailable,
            segment,
            old_device,
            cause,
            message,
        })
    }

    fn permission_checked(
        &mut self,
        service: PermissionService,
        state: PermissionState,
    ) -> anyhow::Result<()> {
        print_line(&PermissionLine {
            kind: LineKind::Permission,
            service,
            state,
        })
    }

    fn after_drain(&mut self, live: &mut LiveSegment<'_>) -> anyhow::Result<LoopControl> {
        let elapsed = live.elapsed();
        if elapsed >= self.next_status {
            self.next_status += Duration::from_secs(1);
            print_line(&StatusLine {
                kind: LineKind::Status,
                elapsed_s: elapsed.as_secs_f64(),
                segment: live.number(),
                mic: live.status_line(Stem::Mic),
                remote: live.status_line(Stem::Remote),
            })?;
        }
        match self.power.try_recv() {
            Ok(PowerEvent::WillSleep(ack)) => return Ok(LoopControl::Sleep(ack)),
            Ok(PowerEvent::Woke) => return Ok(LoopControl::Woke),
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => {}
        }
        if Instant::now() >= self.ends_at {
            return Ok(LoopControl::Stop);
        }
        Ok(LoopControl::Continue)
    }

    fn sleep_block_failed(&mut self, _error: &CaptureError) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Starts the device and power listeners. A failed start is logged and the run goes on
/// without them.
fn watch_power() -> mpsc::Receiver<PowerEvent> {
    let (power_sender, power) = mpsc::channel();
    let on_power = move |event| {
        // The receiver is gone only when the process is ending.
        let _unheard = power_sender.send(event);
    };
    if let Err(error) = watch_devices_and_power(on_power) {
        tracing::warn!(exception.message = %error, "watch.failed");
    }
    power
}

/// Records the requested segment, or the folder's next one, for a fixed length of awake time.
/// A sleep closes the segment; the next one opens on wake.
pub(crate) fn record(request: &RecordRequest) -> anyhow::Result<()> {
    let folder = request.folder.as_path();
    let mut number = match request.segment {
        Some(number) => number,
        None => stem_writer::next_segment_number(folder)?,
    };
    // The folder name holds a call key, which must not reach `call.id`.
    let call_id = request
        .call_id
        .clone()
        .unwrap_or_else(|| MANUAL_CALL_ID.to_owned());
    let power = watch_power();
    let mut printer = StatusPrinter {
        ends_at: Instant::now() + request.length,
        next_status: Duration::from_secs(1),
        power,
    };
    // The run's first segment is the call's start; segments after a wake are mid-call.
    let mut mic_moment = MicMoment::CallStart;
    let mut lid_muted_uid = None;
    loop {
        printer.next_status = Duration::from_secs(1);
        let finished = record_segment(
            &SegmentRequest {
                folder,
                number,
                call_id: &call_id,
                platform: request.platform,
                mic: request.mic,
                mic_moment,
                lid_muted_uid: lid_muted_uid.take(),
            },
            &mut printer,
        )?;
        mic_moment = MicMoment::MidCall;
        lid_muted_uid.clone_from(&finished.lid_muted_uid);
        print_summary(folder, &finished)?;
        match finished.end {
            SegmentEnd::Stopped => return Ok(()),
            SegmentEnd::Sleep(ack) => {
                print_line(&PowerLine {
                    kind: LineKind::SystemSleep,
                    segment: Some(finished.report.number),
                })?;
                ack.allow();
                if !printer.wait_for_wake() {
                    return Ok(());
                }
            }
            SegmentEnd::Woke => {}
        }
        print_line(&PowerLine {
            kind: LineKind::SystemWake,
            segment: None,
        })?;
        if Instant::now() >= printer.ends_at {
            return Ok(());
        }
        number = stem_writer::next_segment_number(folder)?;
    }
}

fn print_summary(folder: &Path, finished: &FinishedSegment) -> anyhow::Result<()> {
    for event in &finished.report.events {
        print_line(event)?;
    }
    let summary_of = |kind: Stem, stem: &RecordStem| {
        finished
            .report
            .stems
            .iter()
            .find(|progress| progress.stem == kind)
            .map(|progress| stem.summary(progress.clone(), finished.stop_host_ns))
    };
    print_line(&SummaryLine {
        kind: LineKind::Summary,
        elapsed_s: finished.elapsed.as_secs_f64(),
        folder: folder.display().to_string(),
        segment: finished.report.number,
        mic: summary_of(Stem::Mic, &finished.mic),
        remote: finished
            .remote
            .as_ref()
            .and_then(|stem| summary_of(Stem::Remote, stem)),
    })
}
