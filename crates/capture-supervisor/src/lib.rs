//! Owns the capture helper process of each call. The app says when a call starts, pauses,
//! resumes and ends; this crate spawns `lifefs-capture record`, speaks its JSON lines, restarts
//! it after a failure, and records each segment in the `capture_segments` table.
//!
//! Privacy rule: no sample reaches disk while a call is paused. `pause` returns, with `Ok` or
//! with an error, only when the helper process has exited or was killed, and only `resume`
//! starts a new one.

mod audio_state;
mod call_metrics;
mod capture_report;
mod closing;
mod device_watch;
mod error;
mod folder_name;
mod helper;
mod helper_slot;
mod lifecycle;
mod lines;
mod live_helpers;
mod liveness;
mod mic_floor;
mod notices;
mod own_recorder;
mod recovery;
mod reports;
mod requests;
mod restart_backoff;
mod run;
mod segments;
mod stem_watch;
mod stop_cut;
mod video;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_core::CallKey;
use lifefs_outbox::Outbox;
use telemetry::CallLogKey;
use tokio::sync::broadcast;

pub use audio_state::CallAudioState;
pub use call_metrics::{set_host_samples, wait_recording_calls};
pub use capture_protocol::{PermissionService, WindowHint};
pub use capture_report::CaptureReport;
pub use error::CaptureError;
pub use folder_name::{call_folder_name, call_key_of_folder, call_start_of_folder};
pub use helper::HelperLogFolders;
pub use helper_slot::HelperRole;
pub use live_helpers::{LiveHelper, live_helpers};
pub use mic_floor::MicFloor;
pub use restart_backoff::AUDIO_LATE_DELAY;
pub use stem_writer::StopMark;
pub use stop_cut::{KeptMarks, StopCutError};

use audio_state::SharedAudioState;
use helper_slot::SharedHelperSlot;
use lifecycle::CaptureProcess;
use run::{CallRun, Input, PAUSE_LIMIT, Request, STOP_LIMIT, Shared, StartedLine};

/// Reports a slow receiver has not read yet. Older ones are dropped.
const REPORT_BACKLOG: usize = 64;
/// A request waits this much longer than the helper's close limit for its answer.
const ANSWER_MARGIN: Duration = Duration::from_secs(5);
/// A pause waits only this much longer than `PAUSE_LIMIT`, then kills the helper itself.
const PAUSE_ANSWER_MARGIN: Duration = Duration::from_secs(1);

/// What the supervisor keeps of one call's thread.
struct CallHandle {
    inputs: Sender<Input>,
    folder: PathBuf,
    helper_slot: SharedHelperSlot,
    audio_state: SharedAudioState,
    thread: JoinHandle<()>,
    stop: StopAnswer,
}

/// Whether the thread answered a stop. The key stays taken until the thread has ended, so a
/// second thread never runs for the same call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopAnswer {
    NotAsked,
    /// The stop went unanswered, so the thread may still be closing.
    Unanswered,
}

/// The captures of every call in progress. Share it by reference or in an `Arc`.
pub struct Supervisor {
    shared: Arc<Shared>,
    media_root: PathBuf,
    calls: Mutex<HashMap<CallKey, CallHandle>>,
}

impl Supervisor {
    /// `helper_log_folders` are the app's log and debug folders; each helper gets them as
    /// `--log-dir` and `--debug-dir`, so its log is one of the telemetry files. `call_log_key`
    /// turns each call key into the id its lines carry, so no line names the call.
    /// `kept_marks` keeps a Stop or a resume a call folder does not take.
    ///
    /// Segment rows and `capture_ended` lines an app that died left open are settled here, before
    /// any capture starts.
    ///
    /// # Errors
    ///
    /// Returns `HelperMissing` when `helper` is not a file, `CreateFolder` when `media_root` or
    /// the folder of `segments_db` cannot be made, and `Segments` when the database fails.
    pub fn new(
        helper: &Path,
        helper_log_folders: HelperLogFolders,
        outbox: Outbox,
        segments_db: &Path,
        media_root: &Path,
        call_log_key: CallLogKey,
        kept_marks: Arc<dyn KeptMarks>,
    ) -> Result<Self, CaptureError> {
        if !helper.is_file() {
            return Err(CaptureError::HelperMissing(helper.to_owned()));
        }
        let state_folder = segments_db
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        for folder in [state_folder, media_root] {
            std::fs::create_dir_all(folder).map_err(|source| CaptureError::CreateFolder {
                folder: folder.to_owned(),
                source,
            })?;
        }
        let (reports, _) = broadcast::channel(REPORT_BACKLOG);
        let segments = segments::SegmentStore::open(segments_db)?;
        recovery::recover(&segments, &outbox);
        Ok(Self {
            shared: Arc::new(Shared {
                helper: helper.to_owned(),
                helper_log_folders,
                stderr_log: state_folder.join(helper::STDERR_FILE_NAME),
                outbox,
                segments,
                reports,
                call_log_key,
                kept_marks,
                unkept_marks: Mutex::new(Vec::new()),
            }),
            media_root: media_root.to_owned(),
            calls: Mutex::new(HashMap::new()),
        })
    }

    fn calls(&self) -> MutexGuard<'_, HashMap<CallKey, CallHandle>> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the capture of a call and returns its folder,
    /// `<media_root>/<call_key>-<UTC start as YYYYMMDDTHHMMSSZ>/`. The helper starts on its own
    /// thread; `CaptureReport::Started` follows the first sample.
    ///
    /// # Errors
    ///
    /// Returns `AlreadyCapturing` when the call key has a capture, or its thread is still
    /// closing after an unanswered stop; `CreateFolder`, or `SpawnThread`.
    pub fn start(&self, call_key: CallKey) -> Result<PathBuf, CaptureError> {
        let mut calls = self.calls();
        if let Some(call) = calls.get(&call_key) {
            match call.stop {
                StopAnswer::Unanswered if call.thread.is_finished() => {
                    calls.remove(&call_key);
                }
                StopAnswer::NotAsked | StopAnswer::Unanswered => {
                    return Err(CaptureError::AlreadyCapturing);
                }
            }
        }
        let folder = self
            .media_root
            .join(call_folder_name(&call_key, Timestamp::now()));
        std::fs::create_dir_all(&folder).map_err(|source| CaptureError::CreateFolder {
            folder: folder.clone(),
            source,
        })?;
        let (inputs_in, inputs) = channel();
        let helper_slot = SharedHelperSlot::new();
        let audio_state = SharedAudioState::new();
        let call_run = CallRun {
            shared: Arc::clone(&self.shared),
            metrics: call_metrics::CallMetrics::open(&self.shared, &call_key),
            log_id: self.shared.call_log_key.log_id(call_key.as_str()),
            call_key: call_key.clone(),
            folder: folder.clone(),
            inputs,
            inputs_from_helper: inputs_in.clone(),
            state: CaptureProcess::Idle,
            audio_state: audio_state.clone(),
            helper: None,
            helper_slot: helper_slot.clone(),
            generation: 0,
            liveness: liveness::Liveness::new(0),
            backoff: restart_backoff::RestartBackoff::default(),
            stem_watch: stem_watch::StemWatch::new(),
            mic_floor: mic_floor::MicFloor::default(),
            notices: notices::Notices::new(),
            deadline: Instant::now(),
            started_line: StartedLine::Owed,
            video: video::VideoRun::new(),
        };
        // Every line of the run carries the call's log id, so concurrent calls stay apart.
        let span = telemetry::spans::call_span(&call_run.log_id);
        let thread = std::thread::Builder::new()
            .name("capture-call".to_owned())
            .spawn(move || span.in_scope(|| call_run.run()))
            .map_err(CaptureError::SpawnThread)?;
        calls.insert(
            call_key,
            CallHandle {
                inputs: inputs_in,
                folder: folder.clone(),
                helper_slot,
                audio_state,
                thread,
                stop: StopAnswer::NotAsked,
            },
        );
        Ok(folder)
    }

    /// Stops the helper so nothing is written, and returns when it is gone. The helper gets
    /// `Stop` and 2 s to exit, then it is killed. A paused call stays paused.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing`, `InvalidTransition` for a stopping capture, or `NoAnswer`. With
    /// `NoAnswer` the call thread was busy for 3 s: the helper was killed from this thread
    /// and none starts before a `resume`. The call counts as paused.
    pub fn pause(&self, call_key: &CallKey) -> Result<(), CaptureError> {
        let helper_slot = self
            .calls()
            .get(call_key)
            .map(|call| call.helper_slot.clone())
            .ok_or(CaptureError::NotCapturing)?;
        let pause = helper_slot.next_pause();
        let outcome = self.ask(
            call_key,
            Request::Pause { pause },
            PAUSE_LIMIT + PAUSE_ANSWER_MARGIN,
        );
        match outcome {
            Err(CaptureError::NoAnswer) => {
                // The pause request stays in the thread's queue: the thread repairs the
                // folder, ends the segment rows and moves to `Paused` when it is free.
                helper_slot.kill_and_bar(pause);
            }
            Ok(())
            | Err(
                CaptureError::InvalidTransition { .. }
                | CaptureError::AlreadyCapturing
                | CaptureError::NotCapturing
                | CaptureError::HelperMissing(_)
                | CaptureError::CreateFolder { .. }
                | CaptureError::SpawnThread(_)
                | CaptureError::Segments(_),
            ) => {}
        }
        outcome
    }

    /// Starts a helper on the folder's next segment.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing`, `InvalidTransition` when the call is not paused, or `NoAnswer`.
    pub fn resume(&self, call_key: &CallKey) -> Result<(), CaptureError> {
        self.ask(call_key, Request::Resume, STOP_LIMIT + ANSWER_MARGIN)
    }

    /// Ends the capture: closes the helper within 12 s, writes `capture_ended` to the outbox
    /// and sends `CaptureReport::Stopped`. A capture with no `capture_started` line writes
    /// nothing and sends `CaptureReport::StoppedEmpty`.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` or `NoAnswer`. After `NoAnswer` the stop stays queued and the key
    /// stays taken until the call's thread has ended.
    pub fn stop(&self, call_key: &CallKey) -> Result<(), CaptureError> {
        let outcome = self.ask(call_key, Request::Stop, STOP_LIMIT + ANSWER_MARGIN);
        let mut calls = self.calls();
        match outcome {
            // The thread ended: the key is free for the next call.
            Ok(()) => {
                calls.remove(call_key);
            }
            Err(CaptureError::NoAnswer) => match calls.get_mut(call_key) {
                Some(call) if call.thread.is_finished() => {
                    calls.remove(call_key);
                }
                Some(call) => call.stop = StopAnswer::Unanswered,
                None => {}
            },
            Err(
                CaptureError::InvalidTransition { .. }
                | CaptureError::AlreadyCapturing
                | CaptureError::NotCapturing
                | CaptureError::HelperMissing(_)
                | CaptureError::CreateFolder { .. }
                | CaptureError::SpawnThread(_)
                | CaptureError::Segments(_),
            ) => {}
        }
        outcome
    }

    /// Tells the call which window its video records. The first hint of an open audio segment
    /// starts the video helper; a hint with another window id moves the recording to it. A hint
    /// equal to the last one changes nothing. The video stops with the audio segment.
    ///
    /// # Errors
    ///
    /// Returns `NotCapturing` when the call key has no capture, or its thread is gone.
    pub fn set_video_window(
        &self,
        call_key: &CallKey,
        window_hint: WindowHint,
    ) -> Result<(), CaptureError> {
        let inputs = self
            .calls()
            .get(call_key)
            .map(|call| call.inputs.clone())
            .ok_or(CaptureError::NotCapturing)?;
        inputs
            .send(Input::Window(window_hint))
            .map_err(|_| CaptureError::NotCapturing)
    }

    /// What the call's audio is doing now. `None` when the call key has no capture.
    #[must_use]
    pub fn audio_state(&self, call_key: &CallKey) -> Option<CallAudioState> {
        self.calls()
            .get(call_key)
            .map(|call| call.audio_state.read())
    }

    /// Asks the helpers of the call whose log id is `log_id` to dump their flight recorders into
    /// the call's dump folder, as at a call problem the detectors found. A call this Mac does not
    /// capture asks nothing.
    pub fn request_recorder_dumps(&self, log_id: &str) {
        let inputs = self
            .calls()
            .iter()
            .find(|(call_key, _)| self.shared.call_log_key.log_id(call_key.as_str()) == log_id)
            .map(|(_, call)| call.inputs.clone());
        if let Some(inputs) = inputs {
            // A call thread that ended has no helper left to dump.
            inputs.send(Input::DumpRecorders).ok();
        }
    }

    /// Every report from now on.
    #[must_use]
    pub fn reports(&self) -> broadcast::Receiver<CaptureReport> {
        self.shared.reports.subscribe()
    }

    fn ask(
        &self,
        call_key: &CallKey,
        request: Request,
        answer_limit: Duration,
    ) -> Result<(), CaptureError> {
        let inputs = self
            .calls()
            .get(call_key)
            .map(|call| call.inputs.clone())
            .ok_or(CaptureError::NotCapturing)?;
        let (answer, answered) = sync_channel(1);
        inputs
            .send(Input::Request { request, answer })
            .map_err(|_| CaptureError::NoAnswer)?;
        answered
            .recv_timeout(answer_limit)
            .map_err(|_| CaptureError::NoAnswer)?
    }
}

impl Drop for Supervisor {
    /// Ends every capture, so no helper outlives the app's supervisor.
    fn drop(&mut self) {
        let call_keys: Vec<CallKey> = self.calls().keys().cloned().collect();
        for call_key in call_keys {
            if let Err(error) = self.stop(&call_key) {
                tracing::warn!(exception.message = %error, "a capture did not stop at shutdown");
            }
        }
    }
}
