//! The process's pipes: commands read from stdin, reports written to stdout.

use std::io::{BufRead as _, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use anyhow::Context as _;
use capture_protocol::{Line, VideoCommand, VideoErrorKind, VideoReport};

/// What reaches the serving loop from stdin, with when it arrived: a stop's close deadline runs
/// from then, however long the loop took to read it.
pub(super) enum HelperInput {
    Command {
        command: VideoCommand,
        received: Instant,
        /// `StopsRead` before this line.
        stops_before: u64,
    },
    StdinClosed {
        received: Instant,
    },
}

/// How many stops the stdin thread has read, stdin's close included. A segment compares it with
/// the count at its start, so a stop still queued behind a slow call skips the next call.
pub(super) type StopsRead = Arc<AtomicU64>;

/// The stops read so far, against the count when the segment's `start` was read.
#[derive(Clone, Copy)]
pub(super) struct StopCount<'a> {
    pub(super) stops: &'a StopsRead,
    pub(super) stops_at_start: u64,
}

impl StopCount<'_> {
    /// A stop or stdin's close waits in the queue for the loop.
    pub(super) fn is_stop_read(self) -> bool {
        self.stops.load(Ordering::Acquire) > self.stops_at_start
    }
}

/// Numbers and writes report lines. The stdin thread and the recording loop share it.
#[derive(Clone)]
pub(super) struct ReportWriter {
    next_seq: Arc<Mutex<u64>>,
}

impl ReportWriter {
    pub(super) fn new() -> Self {
        Self {
            next_seq: Arc::new(Mutex::new(1)),
        }
    }

    pub(super) fn send(&self, report: &VideoReport) -> anyhow::Result<()> {
        // The lock spans the write, so lines leave in seq order.
        let mut next_seq = self.next_seq.lock().unwrap_or_else(PoisonError::into_inner);
        let line = capture_protocol::encode(*next_seq, report)?;
        *next_seq += 1;
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}").context("write a report to stdout")?;
        stdout.flush().context("flush stdout")?;
        Ok(())
    }

    pub(super) fn error(&self, kind: VideoErrorKind, message: String) -> anyhow::Result<()> {
        tracing::error!(error.type = %kind, exception.message = message, "video.error");
        self.send(&VideoReport::Error { kind, message })
    }
}

/// Starts the thread that reads stdin, and returns what it reads and its count of stops.
pub(super) fn start_reader(
    writer: &ReportWriter,
) -> anyhow::Result<(Receiver<HelperInput>, StopsRead)> {
    let (sender, inputs) = mpsc::channel();
    let reader_writer = writer.clone();
    let stops: StopsRead = Arc::new(AtomicU64::new(0));
    let reader_stops = Arc::clone(&stops);
    std::thread::Builder::new()
        .name("stdin".to_owned())
        .spawn(move || read_commands(&sender, &reader_writer, &reader_stops))
        .context("start the stdin thread")?;
    Ok((inputs, stops))
}

/// Parses each stdin line once. A bad line is reported and skipped.
fn read_commands(sender: &Sender<HelperInput>, writer: &ReportWriter, stops: &StopsRead) {
    for line in std::io::stdin().lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                tracing::warn!(exception.message = %error, "stdin.read_failed");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        match capture_protocol::decode::<VideoCommand>(&line) {
            Ok(command) => {
                if !forward_command(command, sender, stops) {
                    return;
                }
            }
            Err(error) => {
                let _unheard = writer.error(
                    VideoErrorKind::BadCommand,
                    format!("not a valid command: {error}"),
                );
            }
        }
    }
    send_stdin_closed(sender, stops);
}

/// Counts a stop and sends the command to the loop. False once the loop is gone.
fn forward_command(
    command: Line<VideoCommand>,
    sender: &Sender<HelperInput>,
    stops: &StopsRead,
) -> bool {
    tracing::info!(message.id = command.seq, "video.command");
    let stops_before = match command.message {
        // Counted before the send, so the loop sees the count no later than the line.
        VideoCommand::Stop => stops.fetch_add(1, Ordering::AcqRel),
        VideoCommand::Start { .. }
        | VideoCommand::Window { .. }
        | VideoCommand::DumpRecorder { .. }
        | VideoCommand::SetDebug { .. } => stops.load(Ordering::Acquire),
    };
    let input = HelperInput::Command {
        command: command.message,
        received: Instant::now(),
        stops_before,
    };
    sender.send(input).is_ok()
}

/// Stdin's close counts as a stop, so a stream call still queued skips.
fn send_stdin_closed(sender: &Sender<HelperInput>, stops: &StopsRead) {
    tracing::info!("stdin.closed");
    stops.fetch_add(1, Ordering::AcqRel);
    let _unheard = sender.send(HelperInput::StdinClosed {
        received: Instant::now(),
    });
}
