//! The thread of one call's capture: it owns the helper, applies each event through `step`
//! and does the work the transition names.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use capture_protocol::{AudioCommand, MicMoment};
use jiff::Timestamp;
use lifefs_core::CallKey;
use lifefs_outbox::Outbox;
use telemetry::DumpReason;
use tokio::sync::broadcast;

use crate::audio_state::SharedAudioState;
use crate::call_metrics::CallMetrics;
use crate::closing::HelperClose;
use crate::helper::{Helper, HelperLogFolders, HelperOutput};
use crate::helper_slot::{HelperRole, PauseId, SharedHelperSlot, SlotSpawn};
use crate::lifecycle::{CaptureEvent, CaptureProcess, Recovery, step};
use crate::liveness::Liveness;
use crate::mic_floor::MicFloor;
use crate::notices::{DumpedHelper, Notices};
use crate::restart_backoff::RestartBackoff;
use crate::segments::SegmentStore;
use crate::stem_watch::StemWatch;
use crate::video::VideoRun;
use crate::{CaptureError, CaptureReport};

/// A stop waits this long for the helper to exit, then kills it.
pub(crate) const STOP_LIMIT: Duration = Duration::from_secs(12);
/// A pause waits this long, then kills: no audio may reach disk long after the user's click.
pub(crate) const PAUSE_LIMIT: Duration = Duration::from_secs(2);
/// A helper that delivers no sample this long after its start command has failed.
pub(crate) const SPAWN_LIMIT: Duration = Duration::from_secs(30);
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
    pub(crate) call_log_key: telemetry::CallLogKey,
    pub(crate) kept_marks: Arc<dyn crate::KeptMarks>,
    /// Stops and resumes neither their folder nor `kept_marks` took, until the app takes them.
    pub(crate) unkept_marks: std::sync::Mutex<Vec<(CallKey, stem_writer::StopMark)>>,
    pub(crate) host_gauges: crate::HostGauges,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Request {
    Pause { pause: PauseId },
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
    /// One line of the video helper, or its end.
    Video {
        generation: u32,
        output: HelperOutput,
    },
    /// The huddle watcher saw the call's window.
    Window(capture_protocol::WindowHint),
    /// A user Stop's cut is held for the folder: run it now if no helper writes the folder.
    RunHeldCut,
    /// A device changed during the restart wait that began at `generation`.
    DevicesChanged { generation: u32 },
    /// The detectors found a call problem: each running helper dumps its recorder.
    DumpRecorders,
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
    /// The call's id in logs and helper commands: a keyed hash, never the call key (decision 78).
    pub(crate) log_id: String,
    pub(crate) folder: PathBuf,
    pub(crate) inputs: Receiver<Input>,
    /// For the stdout thread of each helper.
    pub(crate) inputs_from_helper: Sender<Input>,
    pub(crate) state: CaptureProcess,
    /// What the app reads of `state`.
    pub(crate) audio_state: SharedAudioState,
    /// `Some` while a helper process runs: in `Spawning`, `Recording` and `Asleep`, unless a pause
    /// barred the spawn or the spawn failed.
    pub(crate) helper: Option<Helper>,
    pub(crate) helper_slot: SharedHelperSlot,
    /// Counts helpers, so a line of a closed helper is dropped.
    pub(crate) generation: u32,
    pub(crate) liveness: Liveness,
    pub(crate) backoff: RestartBackoff,
    pub(crate) stem_watch: StemWatch,
    /// The call's metric rows, open while the call thread runs.
    pub(crate) metrics: CallMetrics,
    /// The mic's noise floor, for the speech flag on each level line.
    pub(crate) mic_floor: MicFloor,
    pub(crate) notices: Notices,
    /// When `Spawning` fails or `Restarting` ends. No other state reads it.
    pub(crate) deadline: Instant,
    pub(crate) started_line: StartedLine,
    pub(crate) video: VideoRun,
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
                Ok(Input::Video { generation, output }) => {
                    self.take_video_output(generation, output);
                }
                Ok(Input::Window(window_hint)) => self.window_seen(window_hint),
                Ok(Input::RunHeldCut) => {
                    if self.helper.is_none() {
                        self.run_held_cut();
                    }
                }
                Ok(Input::DevicesChanged { generation }) => self.devices_changed(generation),
                Ok(Input::DumpRecorders) => {
                    self.ask_recorder_dump(DumpedHelper::Audio);
                    self.ask_recorder_dump(DumpedHelper::Video);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.check_clock();
        }
    }

    pub(crate) fn apply(&mut self, event: CaptureEvent) -> Result<(), CaptureError> {
        match step(self.state, event) {
            Ok(next) => {
                log_moved(self.state, next, event);
                let from = self.state;
                self.state = next;
                self.note_moved(from, next);
                Ok(())
            }
            Err(error) => {
                log_refused(self.state, event);
                Err(error)
            }
        }
    }

    pub(crate) fn report(&self, report: CaptureReport) {
        // No receiver is not an error: the app may not listen yet.
        self.shared.reports.send(report).ok();
    }

    /// Spawns a helper and tells it to start the next segment. The state is `Spawning`.
    pub(crate) fn start_helper(&mut self) {
        self.deadline = Instant::now() + SPAWN_LIMIT;
        self.stem_watch.reset();
        self.generation += 1;
        let generation = self.generation;
        let inputs = self.inputs_from_helper.clone();
        let helper_slot = self.helper_slot.clone();
        let spawned = helper_slot.spawn(HelperRole::Audio, || {
            Helper::spawn(
                &self.shared.helper,
                HelperRole::Audio,
                &self.shared.helper_log_folders,
                &self.shared.stderr_log,
                &self.shared.host_gauges,
                move |output| {
                    // The call thread is gone when the call ended.
                    inputs.send(Input::Helper { generation, output }).ok();
                },
            )
        });
        match spawned {
            SlotSpawn::Spawned(helper) => {
                log_spawned(&helper);
                self.start_spawned(helper);
            }
            SlotSpawn::Failed(error) => self.spawn_failed(&error),
            // The queued pause moves this call to `Paused` within a few inputs.
            SlotSpawn::Barred => {
                tracing::info!("capture helper not spawned: a pause waits to be handled");
            }
        }
    }

    fn start_spawned(&mut self, helper: Helper) {
        self.helper = Some(helper);
        if let Err(failure) = self.send_start() {
            self.fail(failure);
        }
    }

    fn spawn_failed(&mut self, error: &std::io::Error) {
        tracing::warn!(exception.message = %error, "capture helper did not spawn");
        self.fail(Failure::SpawnFailed);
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
            .map_err(logged(Failure::SegmentsFailed))?;
        let from_files = stem_writer::next_segment_number(&self.folder)
            .map_err(logged(Failure::SegmentsFailed))?;
        let segment = from_rows.max(from_files);
        self.shared
            .segments
            .request(&self.call_key, &self.folder, segment, Timestamp::now())
            .map_err(logged(Failure::SegmentsFailed))?;
        let mic_moment = match self.started_line {
            StartedLine::Owed => MicMoment::CallStart,
            StartedLine::Written => MicMoment::MidCall,
        };
        helper
            .send(&AudioCommand::Start {
                call_id: self.log_id.clone(),
                folder: self.folder.clone(),
                segment,
                platform: self.call_key.platform(),
                mic_moment,
            })
            .map_err(logged(Failure::StartFailed))?;
        self.liveness = Liveness::new(segment);
        self.deadline = Instant::now() + SPAWN_LIMIT;
        self.audio_segment_opened(segment);
        Ok(())
    }

    /// Ends the helper after a failure and picks the restart. Restarts never end while the call
    /// is live; a device change during the wait brings the restart closer.
    pub(crate) fn fail(&mut self, failure: Failure) {
        self.drop_helper(HelperClose::Failed);
        self.dump_own_recorder(DumpReason::HelperFailed);
        let now = Instant::now();
        let restart = self.backoff.note_audio_failure(now);
        tracing::warn!(
            error.kind = failure.name(),
            retry.delay_ms = u64::try_from(restart.delay.as_millis()).unwrap_or(u64::MAX),
            job.attempt = restart.attempt,
            "capture helper failed and restarts"
        );
        let failed = CaptureEvent::HelperFailed {
            attempt: restart.attempt,
            pace: restart.pace,
            at: Timestamp::now(),
        };
        if self.apply(failed).is_ok() {
            self.deadline = now + restart.delay;
            self.watch_devices(restart);
        }
    }

    fn check_clock(&mut self) {
        let now = Instant::now();
        match self.state {
            CaptureProcess::Recording { recovery } => {
                let files = capture_protocol::Stem::ALL.map(|stem| {
                    self.folder
                        .join(stem_writer::stem_file_name(self.liveness.segment, stem))
                });
                if self.liveness.is_hung(&files) {
                    self.fail(Failure::Hung);
                } else if matches!(recovery, Recovery::From(_)) && self.backoff.is_run_steady(now) {
                    // A refused event is logged by `apply`; the state stays as it was.
                    self.apply(CaptureEvent::RunSteady).ok();
                }
            }
            CaptureProcess::Spawning { .. } => {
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
            | CaptureProcess::Asleep { .. }
            | CaptureProcess::Pausing
            | CaptureProcess::Paused
            | CaptureProcess::Stopping => {}
        }
        self.check_video_clock(now);
    }
}

fn log_moved(from: CaptureProcess, to: CaptureProcess, event: CaptureEvent) {
    tracing::info!(
        lifecycle.name = "capture_process",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        event.name = event.name(),
        "capture process moved"
    );
}

fn log_refused(from: CaptureProcess, event: CaptureEvent) {
    tracing::warn!(
        lifecycle.name = "capture_process",
        lifecycle.from = from.name(),
        event.name = event.name(),
        "capture process refused an event"
    );
}

fn log_spawned(helper: &Helper) {
    tracing::info!(process.pid = helper.pid(), "capture helper spawned");
}

/// Logs the source error, which the restart line does not carry, and names the failure.
fn logged<E: std::fmt::Display>(failure: Failure) -> impl FnOnce(E) -> Failure {
    move |error| {
        tracing::warn!(exception.message = %error, "segment start failed");
        failure
    }
}
