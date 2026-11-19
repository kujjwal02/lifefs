//! The thread of one call's capture: it owns the helper, applies each event through `step`
//! and does the work the transition names.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use capture_protocol::{AudioCommand, MicMoment};
use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallKey};
use lifefs_outbox::Outbox;
use tokio::sync::broadcast;

use crate::helper::{Helper, HelperExit, HelperLogFolders, HelperOutput, HelperProcess};
use crate::lifecycle::{CaptureEvent, CaptureProcess, step};
use crate::liveness::Liveness;
use crate::restart_backoff::{Restart, RestartBackoff};
use crate::segments::{SegmentEnd, SegmentStore};
use crate::silence::Silence;
use crate::{CaptureError, CaptureReport};

/// A stop waits this long for the helper to exit, then kills it.
pub(crate) const STOP_LIMIT: Duration = Duration::from_secs(12);
/// A pause waits this long, then kills: no audio may reach disk long after the user's click.
pub(crate) const PAUSE_LIMIT: Duration = Duration::from_secs(2);
/// A helper that delivers no sample this long after its start command has failed.
const SPAWN_LIMIT: Duration = Duration::from_secs(30);
/// How often the thread checks its deadlines with no event.
const TICK: Duration = Duration::from_secs(1);

/// What every call thread shares.
pub(crate) struct Shared {
    pub(crate) helper: PathBuf,
    pub(crate) helper_log_folders: HelperLogFolders,
    pub(crate) stderr_log: PathBuf,
    pub(crate) outbox: Outbox,
    pub(crate) segments: SegmentStore,
    pub(crate) reports: broadcast::Sender<CaptureReport>,
}

/// The process a pause must end. `Supervisor::pause` reads it when the call thread does not
/// answer, so the kill does not wait for that thread.
pub(crate) enum HelperSlot {
    Empty,
    Running(HelperProcess),
    /// A pause killed the helper and its request still waits in the call thread's queue. No
    /// helper may spawn until the thread has handled that pause.
    Barred,
}

/// The slot of one call, shared by its thread and the supervisor.
#[derive(Clone)]
pub(crate) struct SharedHelperSlot(Arc<Mutex<HelperSlot>>);

impl SharedHelperSlot {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(HelperSlot::Empty)))
    }

    fn slot(&self) -> MutexGuard<'_, HelperSlot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Kills the running helper and bars the next one. When this returns no process of the
    /// call writes to its folder.
    pub(crate) fn kill_and_bar(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Running(process) => process.kill(),
            HelperSlot::Empty | HelperSlot::Barred => {}
        }
        *slot = HelperSlot::Barred;
    }

    /// The helper is gone. A bar stays until the pause that set it is handled.
    fn note_helper_gone(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Running(_) => *slot = HelperSlot::Empty,
            HelperSlot::Empty | HelperSlot::Barred => {}
        }
    }

    /// The call thread handled a pause, so a later resume may spawn.
    fn lift_bar(&self) {
        let mut slot = self.slot();
        match &*slot {
            HelperSlot::Barred => *slot = HelperSlot::Empty,
            HelperSlot::Empty | HelperSlot::Running(_) => {}
        }
    }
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
    pub(crate) helper_slot: SharedHelperSlot,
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
        let helper_slot = self.helper_slot.clone();
        // Held over the spawn, so a pause either bars this spawn or finds its process.
        let mut slot = helper_slot.slot();
        match &*slot {
            HelperSlot::Barred => {
                // The queued pause moves this call to `Paused` within a few inputs.
                tracing::info!("capture helper not spawned: a pause waits to be handled");
                return;
            }
            HelperSlot::Empty | HelperSlot::Running(_) => {}
        }
        let spawned = Helper::spawn(
            &self.shared.helper,
            &self.shared.helper_log_folders,
            &self.shared.stderr_log,
            move |output| {
                // The call thread is gone when the call ended.
                inputs.send(Input::Helper { generation, output }).ok();
            },
        );
        match spawned {
            Ok(helper) => {
                tracing::info!(process.pid = helper.pid(), "capture helper spawned");
                *slot = HelperSlot::Running(helper.process());
                drop(slot);
                self.helper = Some(helper);
                if let Err(failure) = self.send_start() {
                    self.fail(failure);
                }
            }
            Err(error) => {
                drop(slot);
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
        let from_files =
            stem_writer::next_segment_number(&self.folder).map_err(|_| Failure::SegmentsFailed)?;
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
                platform: crate::lines::platform_of(&self.call_key),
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
                tracing::error!(
                    error.kind = failure.name(),
                    "capture helper failed for good"
                );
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
        self.helper_slot.note_helper_gone();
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
                let outcome = self.pause();
                // Every outcome leaves no helper: the states that refuse a pause have none.
                self.helper_slot.lift_bar();
                outcome
            }
            Request::Resume => {
                self.apply(CaptureEvent::ResumeRequested)?;
                self.start_helper();
                Ok(())
            }
            Request::Stop => {
                self.apply(CaptureEvent::StopRequested)?;
                // The close can take `STOP_LIMIT`; the capture ended when the stop came.
                let ended_at = Timestamp::now();
                self.drop_helper(STOP_LIMIT);
                let report = match self.started_line {
                    StartedLine::Written => {
                        // A refused end line is in the log; the folder still has the audio.
                        self.write_line(&CallAudioLine::CaptureEnded {
                            call_key: self.call_key.clone(),
                            at: ended_at,
                        })
                        .ok();
                        CaptureReport::Stopped {
                            call_key: self.call_key.clone(),
                            folder: self.folder.clone(),
                        }
                    }
                    StartedLine::Owed => CaptureReport::StoppedEmpty {
                        call_key: self.call_key.clone(),
                    },
                };
                self.apply(CaptureEvent::HelperClosed)?;
                self.report(report);
                Ok(())
            }
        }
    }

    fn pause(&mut self) -> Result<(), CaptureError> {
        if self.state == CaptureProcess::Paused {
            return Ok(());
        }
        // Check the rule first, then close, then move: `Paused` means the helper is gone.
        step(&self.state, &CaptureEvent::HelperClosedForPause)?;
        self.drop_helper(PAUSE_LIMIT);
        self.apply(CaptureEvent::HelperClosedForPause)
    }

    fn check_clock(&mut self) {
        let now = Instant::now();
        match self.state {
            CaptureProcess::Recording => {
                let files = capture_protocol::Stem::ALL.map(|stem| {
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
}
