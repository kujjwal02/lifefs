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
use tokio::sync::broadcast;

use crate::helper::{AUDIO_SUBCOMMAND, Helper, HelperExit, HelperLogFolders, HelperOutput};
use crate::helper_slot::{HelperRole, SharedHelperSlot, SlotSpawn};
use crate::lifecycle::{CaptureEvent, CaptureProcess, step};
use crate::liveness::Liveness;
use crate::restart_backoff::{Restart, RestartBackoff};
use crate::segments::{SegmentEnd, SegmentStore};
use crate::silence::Silence;
use crate::video::{VideoClose, VideoRun};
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
    /// One line of the video helper, or its end.
    Video {
        generation: u32,
        output: HelperOutput,
    },
    /// The huddle watcher saw the call's window.
    Window(capture_protocol::WindowHint),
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
    /// `Some` while a helper process runs: in `Spawning`, `Recording` and `Asleep`.
    pub(crate) helper: Option<Helper>,
    pub(crate) helper_slot: SharedHelperSlot,
    /// Counts helpers, so a line of a closed helper is dropped.
    pub(crate) generation: u32,
    pub(crate) liveness: Liveness,
    pub(crate) backoff: RestartBackoff,
    pub(crate) silence: Silence,
    /// When `Spawning` fails or `Restarting` ends. No other state reads it.
    pub(crate) deadline: Instant,
    pub(crate) thread_started_at: Instant,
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
                self.state = next;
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
        self.silence.reset();
        self.generation += 1;
        let generation = self.generation;
        let inputs = self.inputs_from_helper.clone();
        let helper_slot = self.helper_slot.clone();
        let spawned = helper_slot.spawn(HelperRole::Audio, || {
            Helper::spawn(
                &self.shared.helper,
                AUDIO_SUBCOMMAND,
                &self.shared.helper_log_folders,
                &self.shared.stderr_log,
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
        self.audio_segment_opened(segment);
        Ok(())
    }

    /// Ends the helper after a failure and picks the restart.
    pub(crate) fn fail(&mut self, failure: Failure) {
        self.drop_helper(HelperClose::Failed);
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
            Restart::GiveUp => self.give_up(failure),
        }
    }

    fn give_up(&mut self, failure: Failure) {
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

    /// Closes the helpers, if they run, by the limit of `close`, and ends the segment rows. Both
    /// get their stop first and close side by side on one deadline. When this returns no process
    /// writes to the folder.
    pub(crate) fn drop_helper(&mut self, close: HelperClose) {
        let began = Instant::now();
        self.silence.reset();
        // Lines the closed helper already queued are stale.
        self.generation += 1;
        let video_stop = self.ask_video_to_stop();
        let end = match (self.helper.take(), close.audio_limit()) {
            (Some(helper), None) => {
                helper.kill();
                SegmentEnd::Interrupted
            }
            (Some(helper), Some(limit)) => match helper.close(&AudioCommand::Stop, began + limit) {
                HelperExit::Clean => SegmentEnd::Closed,
                HelperExit::Forced => SegmentEnd::Interrupted,
            },
            (None, _) => SegmentEnd::Interrupted,
        };
        self.close_video(video_stop, close.video(), began);
        self.helper_slot.note_gone(HelperRole::Audio);
        match end {
            SegmentEnd::Closed => {}
            // A killed writer leaves a WAV header that does not match the file.
            SegmentEnd::Interrupted => self.repair_folder(),
        }
        if let Err(error) = self.shared.segments.end_all(&self.folder, end) {
            tracing::warn!(exception.message = %error, "segment rows were not ended");
        }
    }

    fn repair_folder(&self) {
        if let Err(error) = stem_writer::repair_folder(&self.folder) {
            tracing::warn!(exception.message = %error, "call folder repair failed");
        }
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
            | CaptureProcess::Asleep { .. }
            | CaptureProcess::Pausing
            | CaptureProcess::Paused
            | CaptureProcess::Stopping
            | CaptureProcess::Failed => {}
        }
        self.check_video_clock(now);
    }
}

/// Why the call's helpers close, which sets how long each may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperClose {
    Pause,
    Stop,
    /// The audio helper failed: it is killed at once.
    Failed,
}

impl HelperClose {
    /// The audio helper's limit, or `None` for a kill at once.
    const fn audio_limit(self) -> Option<Duration> {
        match self {
            Self::Pause => Some(PAUSE_LIMIT),
            Self::Stop => Some(STOP_LIMIT),
            Self::Failed => None,
        }
    }

    const fn video(self) -> VideoClose {
        match self {
            Self::Pause => VideoClose::Pause,
            Self::Stop => VideoClose::Stop,
            Self::Failed => VideoClose::AudioFailed,
        }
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
