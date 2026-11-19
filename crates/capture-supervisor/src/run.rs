//! The thread of one call's capture: it owns the helper, applies each event through `step`
//! and does the work the transition names.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use capture_protocol::{AudioCommand, MicMoment};
use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallKey, Platform, SourceKind};
use lifefs_outbox::{Outbox, PendingUpload};
use tokio::sync::broadcast;

use crate::helper::{Helper, HelperExit, HelperOutput};
use crate::lifecycle::{CaptureEvent, CaptureProcess, step};
use crate::liveness::Liveness;
use crate::restart_backoff::{Restart, RestartBackoff};
use crate::segments::{SegmentEnd, SegmentStore};
use crate::silence::Silence;
use crate::{CaptureError, CaptureReport};

/// A stop or a pause waits this long for the helper to exit, then kills it.
pub(crate) const STOP_LIMIT: Duration = Duration::from_secs(12);
/// A helper that delivers no sample this long after its start command has failed.
const SPAWN_LIMIT: Duration = Duration::from_secs(30);
/// How often the thread checks its deadlines with no event.
const TICK: Duration = Duration::from_secs(1);

/// What every call thread shares.
pub(crate) struct Shared {
    pub(crate) helper: PathBuf,
    pub(crate) stderr_log: PathBuf,
    pub(crate) outbox: Outbox,
    pub(crate) segments: SegmentStore,
    pub(crate) reports: broadcast::Sender<CaptureReport>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Request {
    Pause,
    Resume,
    Stop,
}

pub(crate) enum Input {
    Helper {
        generation: u32,
        output: HelperOutput,
    },
    Request {
        request: Request,
        answer: SyncSender<Result<(), CaptureError>>,
    },
}

/// Why a helper run ended without a request.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Failure {
    SpawnFailed,
    StartFailed,
    SegmentsFailed,
    Exited,
    Hung,
    NoSamples,
}

impl Failure {
    const fn name(self) -> &'static str {
        match self {
            Self::SpawnFailed => "spawn_failed",
            Self::StartFailed => "start_failed",
            Self::SegmentsFailed => "segments_failed",
            Self::Exited => "exited",
            Self::Hung => "hung",
            Self::NoSamples => "no_samples",
        }
    }
}

/// Whether the call's `capture_started` line is in the outbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartedLine {
    Owed,
    Written,
}

pub(crate) struct CallRun {
    pub(crate) shared: Arc<Shared>,
    pub(crate) call_key: CallKey,
    pub(crate) folder: PathBuf,
    pub(crate) inputs: Receiver<Input>,
    /// For the stdout thread of each helper.
    pub(crate) inputs_from_helper: Sender<Input>,
    pub(crate) state: CaptureProcess,
    /// `Some` in `Spawning` and `Recording` only.
    pub(crate) helper: Option<Helper>,
    /// Counts helpers, so a line of a closed helper is dropped.
    pub(crate) generation: u32,
    pub(crate) liveness: Liveness,
    pub(crate) backoff: RestartBackoff,
    pub(crate) silence: Silence,
    /// When `Spawning` fails or `Restarting` ends.
    pub(crate) deadline: Instant,
    pub(crate) thread_started_at: Instant,
    pub(crate) started_line: StartedLine,
}

impl CallRun {
    pub(crate) fn run(mut self) {
        if self.apply(CaptureEvent::StartRequested).is_ok() {
            self.start_helper();
        }
        loop {
            match self.inputs.recv_timeout(TICK) {
                Ok(Input::Helper { generation, output }) => {
                    if generation == self.generation {
                        self.take_output(output);
                    }
                }
                Ok(Input::Request { request, answer }) => {
                    let outcome = self.take_request(request);
                    let is_over = self.state == CaptureProcess::Idle;
                    // The caller may have stopped waiting.
                    answer.send(outcome).ok();
                    if is_over {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.check_clock();
        }
    }

    pub(crate) fn apply(&mut self, event: CaptureEvent) -> Result<(), CaptureError> {
        match step(&self.state, &event) {
            Ok(next) => {
                tracing::info!(
                    lifecycle.name = "capture_process",
                    lifecycle.from = self.state.name(),
                    lifecycle.to = next.name(),
                    event.name = event.name(),
                    "capture process moved"
                );
                self.state = next;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(
                    lifecycle.name = "capture_process",
                    lifecycle.from = self.state.name(),
                    event.name = event.name(),
                    "capture process refused an event"
                );
                Err(error)
            }
        }
    }

    fn report(&self, report: CaptureReport) {
        // No receiver is not an error: the app may not listen yet.
        self.shared.reports.send(report).ok();
    }

    /// Spawns a helper and tells it to start the next segment. The state is `Spawning`.
    pub(crate) fn start_helper(&mut self) {
        self.deadline = Instant::now() + SPAWN_LIMIT;
        self.silence.reset();
        self.generation += 1;
        let generation = self.generation;
        let inputs = self.inputs_from_helper.clone();
        let spawned = Helper::spawn(
            &self.shared.helper,
            &self.shared.stderr_log,
            move |output| {
                // The call thread is gone when the call ended.
                inputs.send(Input::Helper { generation, output }).ok();
            },
        );
        match spawned {
            Ok(helper) => {
                tracing::info!(process.pid = helper.pid(), "capture helper spawned");
                self.helper = Some(helper);
                if let Err(failure) = self.send_start() {
                    self.fail(failure);
                }
            }
            Err(error) => {
                tracing::warn!(exception.message = %error, "capture helper did not spawn");
                self.fail(Failure::SpawnFailed);
            }
        }
    }

    /// Reserves the folder's next segment number and sends `start` for it.
    pub(crate) fn send_start(&mut self) -> Result<(), Failure> {
        let Some(helper) = self.helper.as_mut() else {
            return Err(Failure::StartFailed);
        };
        let from_rows = self
            .shared
            .segments
            .next_segment(&self.folder)
            .map_err(|_| Failure::SegmentsFailed)?;
        let from_files = stem_writer::next_segment_number(&self.folder)
            .map_err(|_| Failure::SegmentsFailed)?;
        let segment = from_rows.max(from_files);
        self.shared
            .segments
            .request(&self.call_key, &self.folder, segment, Timestamp::now())
            .map_err(|_| Failure::SegmentsFailed)?;
        let mic_moment = match self.started_line {
            StartedLine::Owed => MicMoment::CallStart,
            StartedLine::Written => MicMoment::MidCall,
        };
        helper
            .send(&AudioCommand::Start {
                call_id: self.call_key.as_str().to_owned(),
                folder: self.folder.clone(),
                segment,
                platform: platform_of(&self.call_key),
                mic_moment,
            })
            .map_err(|_| Failure::StartFailed)?;
        self.liveness = Liveness::new(segment);
        self.deadline = Instant::now() + SPAWN_LIMIT;
        Ok(())
    }

    /// Ends the helper after a failure and picks the restart.
    pub(crate) fn fail(&mut self, failure: Failure) {
        self.drop_helper(Duration::ZERO);
        let now = Instant::now();
        match self.backoff.note_failure(now) {
            Restart::After { delay, attempt } => {
                tracing::warn!(
                    error.kind = failure.name(),
                    retry.delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                    job.attempt = attempt,
                    "capture helper failed and restarts"
                );
                if self.apply(CaptureEvent::HelperFailed { attempt }).is_ok() {
                    self.deadline = now + delay;
                }
            }
            Restart::GiveUp => {
                tracing::error!(error.kind = failure.name(), "capture helper failed for good");
                if self.apply(CaptureEvent::RestartsExhausted).is_ok() {
                    self.report(CaptureReport::Failed {
                        call_key: self.call_key.clone(),
                    });
                }
            }
        }
    }

    /// Closes the helper, if one runs, within `limit`, and ends its segment rows. When this
    /// returns no process writes to the folder.
    fn drop_helper(&mut self, limit: Duration) {
        self.silence.reset();
        // Lines the closed helper already queued are stale.
        self.generation += 1;
        let end = match self.helper.take() {
            Some(helper) if limit.is_zero() => {
                helper.kill();
                SegmentEnd::Interrupted
            }
            Some(helper) => match helper.close(limit) {
                HelperExit::Clean => SegmentEnd::Closed,
                HelperExit::Forced => SegmentEnd::Interrupted,
            },
            None => SegmentEnd::Interrupted,
        };
        match end {
            SegmentEnd::Closed => {}
            // A killed writer leaves a WAV header that does not match the file.
            SegmentEnd::Interrupted => {
                if let Err(error) = stem_writer::repair_folder(&self.folder) {
                    tracing::warn!(exception.message = %error, "call folder repair failed");
                }
            }
        }
        if let Err(error) = self.shared.segments.end_all(&self.folder, end) {
            tracing::warn!(exception.message = %error, "segment rows were not ended");
        }
    }

    fn take_request(&mut self, request: Request) -> Result<(), CaptureError> {
        match request {
            Request::Pause => {
                if self.state == CaptureProcess::Paused {
                    return Ok(());
                }
                // Check the rule first, then close, then move: `Paused` means the helper is gone.
                step(&self.state, &CaptureEvent::HelperClosedForPause)?;
                self.drop_helper(STOP_LIMIT);
                self.apply(CaptureEvent::HelperClosedForPause)
            }
            Request::Resume => {
                self.apply(CaptureEvent::ResumeRequested)?;
                self.start_helper();
                Ok(())
            }
            Request::Stop => {
                self.apply(CaptureEvent::StopRequested)?;
                self.drop_helper(STOP_LIMIT);
                match self.started_line {
                    StartedLine::Written => {
                        let at = Timestamp::now();
                        self.write_line(&CallAudioLine::CaptureEnded {
                            call_key: self.call_key.clone(),
                            at,
                        });
                    }
                    StartedLine::Owed => {}
                }
                self.apply(CaptureEvent::HelperClosed)?;
                self.report(CaptureReport::Stopped {
                    call_key: self.call_key.clone(),
                    folder: self.folder.clone(),
                });
                Ok(())
            }
        }
    }

    fn check_clock(&mut self) {
        let now = Instant::now();
        match self.state {
            CaptureProcess::Recording => {
                let files = capture_protocol::Stem::ALL
                    .map(|stem| {
                        self.folder
                            .join(stem_writer::stem_file_name(self.liveness.segment, stem))
                    });
                if self.liveness.is_hung(&files) {
                    self.fail(Failure::Hung);
                }
            }
            CaptureProcess::Spawning => {
                if now >= self.deadline {
                    self.fail(Failure::NoSamples);
                }
            }
            CaptureProcess::Restarting { .. } => {
                if now >= self.deadline && self.apply(CaptureEvent::RestartDue).is_ok() {
                    self.start_helper();
                }
            }
            CaptureProcess::Idle
            | CaptureProcess::Paused
            | CaptureProcess::Stopping
            | CaptureProcess::Failed => {}
        }
    }

    /// Puts one line of the call into the outbox. `at` of the line is its observation time.
    pub(crate) fn write_line(&self, line: &CallAudioLine) {
        let observed_at = match line {
            CallAudioLine::CaptureStarted { at, .. }
            | CallAudioLine::CaptureEnded { at, .. }
            | CallAudioLine::TranscriptsComplete { at, .. } => *at,
            CallAudioLine::TranscriptWindow {
                window_started_at, ..
            } => *window_started_at,
        };
        let body = match serde_json::to_string(line) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(exception.message = %error, "call audio line did not encode");
                return;
            }
        };
        let upload = PendingUpload {
            source: SourceKind::CallAudio,
            external_id: line.external_id(),
            stream_key: self.call_key.as_str().to_owned(),
            observed_at,
            body,
        };
        if let Err(error) = self.shared.outbox.enqueue(upload) {
            tracing::error!(exception.message = %error, "call audio line was not stored");
        }
    }
}

/// A Meet code is three, four and three lowercase letters. Every other key is a huddle id.
fn platform_of(call_key: &CallKey) -> Platform {
    let parts: Vec<&str> = call_key.as_str().split('-').collect();
    let is_meet_code = parts.iter().map(|part| part.len()).eq([3, 4, 3])
        && parts
            .iter()
            .all(|part| part.bytes().all(|byte| byte.is_ascii_lowercase()));
    if is_meet_code {
        Platform::Meet
    } else {
        Platform::Slack
    }
}
