//! `lifefs-capture record`: the process the app supervises. It reads commands from stdin and writes
//! reports to stdout, one JSON line each, in the `capture-protocol` shapes. stdout carries
//! nothing else; logs go to stderr. Closing stdin stops the segment, then the process exits.
//! Closing stdin stops within 1 s once its devices are open. A sleep closes the segment and
//! reports `system_sleep`; on wake the process reports `system_wake` and waits for the app's
//! next `start`, since the app owns the call's segment numbers.

mod reports;
mod segment_observer;

use std::io::BufRead as _;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use anyhow::Context as _;
use capture::PowerEvent;
use capture_protocol::{AudioCommand, AudioErrorKind, AudioReport, MicMoment, Platform};

use self::reports::{ReportWriter, ReportedPermissions};
use self::segment_observer::AudioObserver;
use crate::MicChoice;
use crate::app_requests::{follow_debug_mode, join_recorder_dumps, spawn_recorder_dump};
use crate::record::{
    FinishedSegment, SegmentEnd, SegmentError, SegmentObserver as _, SegmentRequest,
};

/// Each heartbeat carries one second of stem levels, so the app's 1 s metric rows need no
/// second message kind.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

/// What reaches the serving loop: commands from stdin, its close, and power events.
enum HelperInput {
    Command(AudioCommand),
    StdinClosed,
    Power(PowerEvent),
}

/// Serves commands until stdin closes. Returns an error, and so exits non-zero, when a segment
/// fails: the app then restarts the process with the next segment number.
pub(crate) fn serve(mic: MicChoice) -> anyhow::Result<()> {
    let served = serve_commands(mic);
    // The process ends when this returns, and a dump cut off there loses its last lines.
    join_recorder_dumps();
    served
}

fn serve_commands(mic: MicChoice) -> anyhow::Result<()> {
    let writer = ReportWriter::new();
    let inputs = watch_inputs(&writer)?;
    tracing::info!(process.pid = std::process::id(), "audio.ready");
    let mut serving = Serving {
        mic,
        writer,
        inputs,
        permissions: ReportedPermissions::default(),
        idle: IdleInputs::default(),
        lid_muted_uid: None,
    };
    loop {
        let Some(command) = serving
            .idle
            .next_command(&serving.inputs, &serving.writer)?
        else {
            return Ok(());
        };
        if serving.run_command(command)?.is_break() {
            return Ok(());
        }
    }
}

/// What the serving loop keeps from one command to the next.
struct Serving {
    mic: MicChoice,
    writer: ReportWriter,
    inputs: Receiver<HelperInput>,
    permissions: ReportedPermissions,
    idle: IdleInputs,
    /// The built-in mic a closed lid muted, carried to the call's next segment.
    lid_muted_uid: Option<String>,
}

/// The fields of a `start` command.
struct SegmentStart {
    call_id: String,
    folder: PathBuf,
    segment: u32,
    platform: Platform,
    mic_moment: MicMoment,
}

impl Serving {
    /// Runs one command that arrived with no segment open. Breaks when the process must end.
    fn run_command(&mut self, command: AudioCommand) -> anyhow::Result<ControlFlow<()>> {
        match command {
            // A stop cancels a start that waits for the wake.
            AudioCommand::Stop if self.idle.deferred_start.take().is_some() => {
                tracing::info!("start.cancelled");
            }
            AudioCommand::Stop => self.writer.error(
                AudioErrorKind::BadCommand,
                "stop arrived with no segment open".to_owned(),
            )?,
            AudioCommand::DumpRecorder { path } => spawn_recorder_dump(path),
            AudioCommand::SetDebug { until } => follow_debug_mode(until.as_deref()),
            AudioCommand::Start {
                call_id,
                folder,
                segment,
                platform,
                mic_moment,
            } => {
                return self.record_and_report(&SegmentStart {
                    call_id,
                    folder,
                    segment,
                    platform,
                    mic_moment,
                });
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    /// Records one segment and reports how it closed. Breaks when stdin closed during it.
    fn record_and_report(&mut self, start: &SegmentStart) -> anyhow::Result<ControlFlow<()>> {
        let mut observer = AudioObserver {
            writer: &self.writer,
            inputs: &self.inputs,
            permissions: &mut self.permissions,
            next_heartbeat: HEARTBEAT_INTERVAL,
            is_stdin_closed: false,
        };
        let _span = segment_span(&start.call_id, start.segment);
        let request = SegmentRequest {
            folder: &start.folder,
            number: start.segment,
            call_id: &start.call_id,
            platform: start.platform,
            mic: self.mic,
            mic_moment: start.mic_moment,
            lid_muted_uid: self.lid_muted_uid.take(),
        };
        match crate::record::record_segment(&request, &mut observer) {
            Ok(finished) => {
                self.lid_muted_uid.clone_from(&finished.lid_muted_uid);
                self.idle.is_asleep = matches!(finished.end, SegmentEnd::Sleep(_));
                report_finished(&mut observer, &self.writer, finished)
            }
            Err(error) => Err(report_segment_failure(&self.writer, error)),
        }
    }
}

/// The span every log line of one segment carries.
fn segment_span(call_id: &str, segment: u32) -> tracing::span::EnteredSpan {
    tracing::info_span!(
        "capture.segment",
        call.id = %call_id,
        segment.number = segment
    )
    .entered()
}

/// Starts the power watch and the stdin thread, which both feed the serving loop.
fn watch_inputs(writer: &ReportWriter) -> anyhow::Result<Receiver<HelperInput>> {
    let (sender, inputs) = mpsc::channel();
    let power_sender = sender.clone();
    let on_power = move |event| {
        // The receiver is gone only when the process is ending.
        let _unheard = power_sender.send(HelperInput::Power(event));
    };
    if let Err(error) = crate::record::watch_devices_and_power(on_power) {
        writer.error(AudioErrorKind::WatchFailed, error.to_string())?;
    }
    let reader_writer = writer.clone();
    std::thread::Builder::new()
        .name("stdin".to_owned())
        .spawn(move || read_commands(&sender, &reader_writer))
        .context("start the stdin thread")?;
    Ok(inputs)
}

/// Reports a closed segment. Breaks when stdin closed during it, so the process ends.
fn report_finished(
    observer: &mut AudioObserver<'_>,
    writer: &ReportWriter,
    finished: FinishedSegment,
) -> anyhow::Result<ControlFlow<()>> {
    let number = finished.report.number;
    let is_stdin_closed = observer.is_stdin_closed;
    let reported = observer
        .segment_events(number, finished.report.events)
        .and_then(|()| writer.send(&AudioReport::Stopped { segment: number }))
        .and_then(|()| report_segment_end(writer, number, finished.end));
    if is_stdin_closed {
        // An app that quit closed stdin and stdout together.
        if let Err(error) = reported {
            tracing::info!(exception.message = %error, "stop.unreported");
        }
        return Ok(ControlFlow::Break(()));
    }
    reported?;
    Ok(ControlFlow::Continue(()))
}

/// Reports why a segment failed. Returns the error the process exits with.
fn report_segment_failure(writer: &ReportWriter, error: SegmentError) -> anyhow::Error {
    let kind = match &error {
        SegmentError::Start(_) => AudioErrorKind::SegmentStartFailed,
        SegmentError::Open(_) => AudioErrorKind::DeviceOpenFailed,
        SegmentError::Write(_) => AudioErrorKind::WriteFailed,
        SegmentError::Close(_) => AudioErrorKind::SegmentCloseFailed,
        SegmentError::RebuildLimit { .. } => AudioErrorKind::TapRebuildLimit,
        // No one reads stdout any more.
        SegmentError::Report(_) => return error.into(),
    };
    // The exit code tells the app too, so a failed report adds nothing.
    let _unheard = writer.error(kind, error.to_string());
    error.into()
}

/// The serving loop's state between segments. Between a sleep and its wake the devices may be
/// gone, so a start waits for the wake.
#[derive(Default)]
struct IdleInputs {
    is_asleep: bool,
    deferred_start: Option<AudioCommand>,
}

impl IdleInputs {
    /// The next command to run, after handling power events. `None` once stdin closed.
    fn next_command(
        &mut self,
        inputs: &Receiver<HelperInput>,
        writer: &ReportWriter,
    ) -> anyhow::Result<Option<AudioCommand>> {
        loop {
            if !self.is_asleep
                && let Some(start) = self.deferred_start.take()
            {
                return Ok(Some(start));
            }
            // The power senders live as long as the process, so this never disconnects.
            let Ok(input) = inputs.recv() else {
                return Ok(None);
            };
            match input {
                HelperInput::Command(start @ AudioCommand::Start { .. }) if self.is_asleep => {
                    tracing::info!("start.deferred_until_wake");
                    self.deferred_start = Some(start);
                }
                HelperInput::Command(command) => return Ok(Some(command)),
                // A closed stdin with no segment open: the app is done with this process.
                HelperInput::StdinClosed => return Ok(None),
                HelperInput::Power(event) => self.follow_power(event, writer)?,
            }
        }
    }

    /// Tracks a sleep or a wake that arrived with no segment open, and reports it.
    fn follow_power(&mut self, event: PowerEvent, writer: &ReportWriter) -> anyhow::Result<()> {
        match event {
            PowerEvent::WillSleep(ack) => {
                log_sleep_without_segment();
                self.is_asleep = true;
                let reported = writer.send(&AudioReport::SystemSleep { segment: None });
                ack.allow();
                reported
            }
            PowerEvent::Woke => {
                log_wake_without_segment();
                self.is_asleep = false;
                writer.send(&AudioReport::SystemWake)
            }
        }
    }
}

fn log_sleep_without_segment() {
    tracing::info!("power.will_sleep");
}

fn log_wake_without_segment() {
    tracing::info!("power.woke");
}

/// Reports why a closed segment ended, after its `stopped`. A sleep is allowed only once the
/// app has heard that the segment closed.
fn report_segment_end(writer: &ReportWriter, number: u32, end: SegmentEnd) -> anyhow::Result<()> {
    match end {
        SegmentEnd::Stopped => Ok(()),
        SegmentEnd::Sleep(ack) => {
            let reported = writer.send(&AudioReport::SystemSleep {
                segment: Some(number),
            });
            ack.allow();
            reported
        }
        SegmentEnd::Woke => writer.send(&AudioReport::SystemWake),
    }
}

/// Parses each stdin line once. A bad line is reported and skipped. At EOF it sends
/// `StdinClosed`, which is how the recording loop hears that stdin closed.
fn read_commands(sender: &mpsc::Sender<HelperInput>, writer: &ReportWriter) {
    for line in std::io::stdin().lock().lines() {
        let Some(line) = readable_line(line) else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        if forward_command_line(&line, sender, writer).is_break() {
            return;
        }
    }
    tracing::info!("stdin.closed");
    let _unheard = sender.send(HelperInput::StdinClosed);
}

/// The line stdin gave, or `None` when the read failed and stdin counts as closed.
fn readable_line(line: std::io::Result<String>) -> Option<String> {
    match line {
        Ok(line) => Some(line),
        Err(error) => {
            tracing::warn!(exception.message = %error, "stdin.read_failed");
            None
        }
    }
}

/// Sends one parsed command to the serving loop, or reports the bad line. Breaks when the
/// serving loop is gone.
fn forward_command_line(
    line: &str,
    sender: &mpsc::Sender<HelperInput>,
    writer: &ReportWriter,
) -> ControlFlow<()> {
    match capture_protocol::decode::<AudioCommand>(line) {
        Ok(command) => {
            tracing::info!(message.id = command.seq, "audio.command");
            if sender.send(HelperInput::Command(command.message)).is_err() {
                return ControlFlow::Break(());
            }
        }
        Err(error) => {
            let _unheard = writer.error(
                AudioErrorKind::BadCommand,
                format!("not a valid command: {error}"),
            );
        }
    }
    ControlFlow::Continue(())
}
