//! Runs one case: a debug helper with the case's faults, answered as the desktop's capture
//! supervisor answers it, and the detectors fed once a second as the desktop's detector feed
//! feeds them.
//!
//! The answers: `start` at launch, `start` for the next segment at a `system_wake` with no
//! segment open, and a new process 1 s after any exit. A video `permission_denied` is final for
//! the call, as in the supervisor: no new process starts, so the problem stays raised.

use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use capture_protocol::report_lines::{log_audio_level, log_audio_report};
use capture_protocol::{
    AudioCommand, AudioReport, MicMoment, Platform, VideoCommand, VideoErrorKind, VideoReport,
    WindowHint,
};
use jiff::Timestamp;
use lifefs_capture_supervisor::MicFloor;
use lifefs_detectors::{Change, Edge, Host, TraceKey, problem_lines};
use telemetry::TappedLines;
use telemetry::trace::TraceId;

use crate::cases::{CASE_LENGTH, Case, HelperKind, WakeAnswer, timetable_from};
use crate::running_helper::{HelperEvent, HelperLaunch, RunningHelper};

const TICK_INTERVAL: Duration = Duration::from_secs(1);
/// The supervisor's first restart delay.
const FAILED_RESPAWN_GAP: Duration = Duration::from_secs(1);

/// What the whole run shares.
pub(crate) struct Setup {
    pub helper_path: PathBuf,
    pub out: PathBuf,
    pub lines: TappedLines,
    pub host: Host,
    /// A Finder window for the video cases.
    pub window_hint: Option<WindowHint>,
}

/// Where one case writes.
pub(crate) struct CasePaths {
    /// The call's log id on every line of the case.
    pub call_id: String,
    pub trace: TraceKey,
    pub call_folder: PathBuf,
    pub debug_folder: PathBuf,
    pub replay_folder: PathBuf,
}

impl CasePaths {
    pub(crate) fn of(out: &Path, case: &Case) -> Self {
        let call_id = format!("capture-check-{}", case.name);
        Self {
            trace: TraceKey::new(&TraceId::for_call(&call_id).to_string()),
            call_id,
            call_folder: out.join("calls").join(case.name),
            debug_folder: out.join("debug").join(case.name),
            replay_folder: out.join("replay").join(case.name),
        }
    }
}

/// When the case ran, and what its detectors said live.
pub(crate) struct CaseRun {
    pub started_at: Timestamp,
    pub edges: Vec<Edge>,
}

/// Runs the case for `CASE_LENGTH`, then stops its helper.
///
/// # Errors
///
/// Fails when a folder cannot be made or a helper cannot start or be written to.
pub(crate) fn run_case(setup: &mut Setup, case: &Case) -> anyhow::Result<CaseRun> {
    let paths = CasePaths::of(&setup.out, case);
    for folder in [
        &paths.call_folder,
        &paths.debug_folder,
        &paths.replay_folder,
    ] {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("could not create {}", folder.display()))?;
    }
    let started = Instant::now();
    let started_at = Timestamp::now();
    let mut driver = CaseDriver {
        case,
        paths: &paths,
        started,
        segment: 1,
        respawn_at: None,
        fate: HelperFate::Restartable,
        mic_floor: MicFloor::default(),
        edges: Vec::new(),
    };
    // The detectors open a call only on its opening moment, which the desktop's capture driver
    // logs; this check stands in for that driver, so it logs the same moments.
    log_call_moment(&paths.call_id, "call.started");
    let mut helper = driver.spawn(setup)?;
    driver.send_start(setup, &mut helper)?;
    let mut next_tick = started + TICK_INTERVAL;
    while started.elapsed() < CASE_LENGTH {
        let wait = next_tick.saturating_duration_since(Instant::now());
        match helper.events.recv_timeout(wait) {
            Ok(HelperEvent::Report(text)) => driver.take_report(setup, &mut helper, &text)?,
            Ok(HelperEvent::Exited) => driver.take_exit(&mut helper),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
        }
        if driver.respawn_at.is_some_and(|at| Instant::now() >= at) {
            driver.respawn_at = None;
            driver.stop(&mut helper);
            helper = driver.spawn(setup)?;
            driver.segment += 1;
            driver.send_start(setup, &mut helper)?;
        }
        if Instant::now() >= next_tick {
            next_tick += TICK_INTERVAL;
            driver.tick(setup, &mut helper);
        }
    }
    driver.stop(&mut helper);
    log_call_moment(&paths.call_id, "call.ended");
    driver.tick(setup, &mut helper);
    let edges = driver.edges;
    setup.host.forget(&paths.trace);
    Ok(CaseRun { started_at, edges })
}

/// Whether the helper may start again after it stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelperFate {
    Restartable,
    /// The video helper reported `permission_denied`.
    EndedForCall,
}

struct CaseDriver<'a> {
    case: &'a Case,
    paths: &'a CasePaths,
    started: Instant,
    segment: u32,
    respawn_at: Option<Instant>,
    fate: HelperFate,
    mic_floor: MicFloor,
    edges: Vec<Edge>,
}

impl CaseDriver<'_> {
    fn spawn(&self, setup: &Setup) -> anyhow::Result<RunningHelper> {
        let timetable = timetable_from(self.case.timetable, self.started.elapsed().as_secs());
        let helper = RunningHelper::spawn(&HelperLaunch {
            helper_path: &setup.helper_path,
            kind: self.case.helper,
            timetable: &timetable,
            log_dir: &setup.out.join("logs"),
            debug_dir: &setup.out.join("debug"),
        })?;
        tracing::info!(
            call.id = self.paths.call_id,
            capture.helper = self.case.helper.subcommand(),
            inject.schedule = timetable,
            "capture check started a helper"
        );
        Ok(helper)
    }

    fn send_start(&self, setup: &Setup, helper: &mut RunningHelper) -> anyhow::Result<()> {
        let folder = self.paths.call_folder.clone();
        let call_id = self.paths.call_id.clone();
        match self.case.helper {
            HelperKind::Audio => helper.send(&AudioCommand::Start {
                call_id,
                folder,
                segment: self.segment,
                platform: Platform::Meet,
                mic_moment: if self.segment == 1 {
                    MicMoment::CallStart
                } else {
                    MicMoment::MidCall
                },
            }),
            HelperKind::Video => helper.send(&VideoCommand::Start {
                call_id,
                folder,
                segment: self.segment,
                audio_segment: self.segment,
                platform: Platform::Meet,
                window_hint: setup
                    .window_hint
                    .clone()
                    .context("a video case needs a Finder window")?,
            }),
        }
    }

    fn take_report(
        &mut self,
        setup: &Setup,
        helper: &mut RunningHelper,
        text: &str,
    ) -> anyhow::Result<()> {
        match self.case.helper {
            HelperKind::Audio => self.take_audio_report(setup, helper, text),
            HelperKind::Video => {
                self.take_video_report(text);
                Ok(())
            }
        }
    }

    /// Logs the report as the supervisor does, and answers a wake.
    fn take_audio_report(
        &mut self,
        setup: &Setup,
        helper: &mut RunningHelper,
        text: &str,
    ) -> anyhow::Result<()> {
        let Ok(line) = capture_protocol::decode::<AudioReport>(text) else {
            tracing::warn!("the helper sent a line that is not a report");
            return Ok(());
        };
        log_audio_report(&self.paths.call_id, &line.message);
        // The floor reads every report, as in the supervisor, so a new mic stream starts fresh.
        self.mic_floor.note_report(&line.message);
        match line.message {
            AudioReport::Heartbeat {
                mic_level,
                remote_level,
                ..
            } => log_audio_level(
                &self.paths.call_id,
                mic_level,
                remote_level,
                self.mic_floor.speech(mic_level),
            ),
            AudioReport::SystemWake => match self.case.wake_answer {
                WakeAnswer::Start => {
                    self.segment += 1;
                    self.send_start(setup, helper)?;
                }
                WakeAnswer::Withheld => {}
            },
            AudioReport::Recording { .. }
            | AudioReport::DeviceChanged { .. }
            | AudioReport::Gap { .. }
            | AudioReport::Rotated { .. }
            | AudioReport::StreamLost { .. }
            | AudioReport::MicUnavailable { .. }
            | AudioReport::Permission { .. }
            | AudioReport::SystemSleep { .. }
            | AudioReport::Stopped { .. }
            | AudioReport::Error { .. } => {}
        }
        Ok(())
    }

    /// Logs the report as the supervisor does.
    fn take_video_report(&mut self, text: &str) {
        let Ok(line) = capture_protocol::decode::<VideoReport>(text) else {
            tracing::warn!("the helper sent a line that is not a report");
            return;
        };
        capture_protocol::log_video_report(&self.paths.call_id, &line.message);
        if let VideoReport::Error {
            kind: VideoErrorKind::PermissionDenied,
            ..
        } = line.message
        {
            self.fate = HelperFate::EndedForCall;
        }
    }

    fn take_exit(&mut self, helper: &mut RunningHelper) {
        let Some(reason) = helper.take_exit() else {
            return;
        };
        if self.fate == HelperFate::EndedForCall {
            return;
        }
        tracing::warn!(
            call.id = self.paths.call_id,
            capture.helper = self.case.helper.subcommand(),
            exception.message = reason,
            "a capture helper failed; restarting"
        );
        self.respawn_at = Some(Instant::now() + FAILED_RESPAWN_GAP);
    }

    /// Feeds the detectors the lines since the last tick, logs their verdicts, and dumps every
    /// recorder at a raise.
    fn tick(&mut self, setup: &mut Setup, helper: &mut RunningHelper) {
        let lines: Vec<_> = setup
            .lines
            .drain()
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        let output = setup.host.feed(&lines, Timestamp::now());
        for edge in output
            .edges
            .iter()
            .filter(|edge| edge.call == self.paths.trace)
        {
            problem_lines::log_edge(edge);
            match edge.change {
                Change::Raised(_) | Change::Changed { .. } => self.dump_recorders(helper),
                Change::Cleared(_) => {}
            }
            self.edges.push(edge.clone());
        }
        for notice in output
            .notices
            .iter()
            .filter(|notice| notice.call == self.paths.trace)
        {
            problem_lines::log_notice(notice);
        }
    }

    fn stop(&self, helper: &mut RunningHelper) {
        if helper.is_serving() {
            let sent = match self.case.helper {
                HelperKind::Audio => helper.send(&AudioCommand::Stop),
                HelperKind::Video => helper.send(&VideoCommand::Stop),
            };
            if let Err(error) = sent {
                tracing::warn!(exception.message = %error, "could not send stop to the helper");
            }
        }
        helper.wait_for_exit();
    }

    fn dump_recorders(&self, helper: &mut RunningHelper) {
        self.dump_own_recorder();
        let path = self
            .paths
            .debug_folder
            .join(self.case.helper.recorder_file_name());
        let sent = match self.case.helper {
            HelperKind::Audio => helper.send(&AudioCommand::DumpRecorder { path }),
            HelperKind::Video => helper.send(&VideoCommand::DumpRecorder { path }),
        };
        if let Err(error) = sent {
            tracing::warn!(exception.message = %error, "could not ask the helper for its recorder");
        }
    }

    fn dump_own_recorder(&self) {
        let own_path = self
            .paths
            .debug_folder
            .join(telemetry::Service::CaptureCheck.recorder_file_name());
        if let Err(error) = telemetry::dump_recorder(&own_path, telemetry::DumpReason::CallProblem)
        {
            tracing::warn!(exception.message = %error, "could not dump the check's recorder");
        }
    }
}

/// Logs a call moment line as the desktop's capture driver does (`capture/moments.rs`).
fn log_call_moment(call_id: &str, event_name: &'static str) {
    tracing::info!(event.name = event_name, call.id = call_id, "a call moment");
}
