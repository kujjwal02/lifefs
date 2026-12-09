//! Meet tab video: the extension's fMP4 fragments go into the call folder the capture supervisor
//! made for the meeting, in the segment files `video_capture::TabVideoWriter` names.
//!
//! The host learns the folder by the supervisor's own rule: `<data_dir>/calls/<meeting
//! code>-<UTC start as YYYYMMDDTHHMMSSZ>/`, the newest one for the code. The tab capture can
//! start before the supervisor makes that folder, so early fragments wait for it. A video fault is
//! logged and never ends the port, because the port also carries the call's captions.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use lifefs_core::CallAdmission;
use lifefs_outbox::{Outbox, OutboxError};
use serde::Deserialize;
use ts_rs::TS;
use video_capture::{
    AudioPairing, TabFragment, TabFragmentOutcome, TabSegmentEnd, TabVideoWriter, VideoCodec,
};

mod call_folder;
mod stop_gate;

use call_folder::{FolderWanted, PairedAudio, open_writer};

/// The folder under the data folder that holds one folder per call, as the desktop names it.
const CALLS_FOLDER: &str = "calls";

/// Fragments one session holds while its call is not judged or its call folder does not exist
/// yet, oldest dropped first.
/// The extension holds as many while the host is away, about a second of video each.
const MAX_HELD_FRAGMENTS: usize = 30;

/// While a call wants its tab video, the host repeats `call_status` this often, changed or not.
/// The extension stops capturing after 10 s without one, so a lost stop cannot leave it recording.
const VIDEO_STATUS_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the heartbeat owes a `call_status`, `since_last` after the last one.
pub(crate) fn is_video_heartbeat_due(
    is_video_wanted: bool,
    since_last: std::time::Duration,
) -> bool {
    is_video_wanted && since_last >= VIDEO_STATUS_HEARTBEAT
}

/// The codec of a fragment, as the offscreen document names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FragmentCodec {
    Hevc,
    H264,
}

impl FragmentCodec {
    const fn video_codec(self) -> VideoCodec {
        match self {
            Self::Hevc => VideoCodec::Hevc,
            Self::H264 => VideoCodec::H264,
        }
    }
}

/// One fMP4 fragment of the Meet tab, bytes as base64 because the port carries JSON.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct VideoFragmentFrame {
    pub session_id: String,
    /// The code in the Meet tab's address, which is the call key of the call folder.
    pub meeting_code: String,
    pub capture_id: String,
    pub part: u32,
    pub codec: FragmentCodec,
    pub width_px: u32,
    pub height_px: u32,
    pub init_base64: String,
    #[ts(type = "number")]
    pub index: u64,
    pub first_frame_utc_ms: f64,
    pub duration_ms: f64,
    pub frame_count: u32,
    pub part_clock_offset_ms: Option<f64>,
    pub clock_offset_ms: Option<f64>,
    pub playback_latency_ms: Option<f64>,
    pub playback_base_latency_ms: Option<f64>,
    pub bytes_base64: String,
}

/// What the tab capture of one session does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum VideoCaptureState {
    /// Chrome gives the tab's stream only after the user opens the popup or the menu entry there.
    NeedsClick,
    Capturing,
    Stopped,
    Failed,
}

/// A change of one session's tab capture.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct VideoStateFrame {
    pub session_id: String,
    pub state: VideoCaptureState,
    /// Why it stopped or failed, in the extension's words.
    pub detail: Option<String>,
}

/// Why a fragment was not written.
#[derive(Debug, thiserror::Error)]
enum TabVideoError {
    #[error("the meeting code cannot name a call folder")]
    MeetingCode,
    #[error("no call folder exists for the meeting yet")]
    NoCallFolder,
    #[error("the call folder has no audio segment to pair with yet")]
    NoAudioSegment,
    #[error("the capture ended while its fragments waited for a judgement, folder or audio")]
    EndedWaiting,
    #[error("the session's call start has not reached the host yet")]
    Unjudged,
    #[error("cannot list the calls folder: {0}")]
    ListCalls(#[source] std::io::Error),
    #[error("a base64 field does not decode: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("the first frame time is outside the calendar")]
    FirstFrameTime,
    #[error("the video writer failed: {0}")]
    Writer(#[from] video_capture::VideoWriterError),
}

/// One session's tab video: waiting for the supervisor's call folder, or writing into it.
enum SessionVideo {
    /// The fragments so far, in order. `drops` says whether the drop log is written, so a
    /// folder that never comes logs once per session.
    AwaitingFolder {
        held: VecDeque<TabFragment>,
        drops: HeldDrops,
    },
    Writing {
        writer: Box<TabVideoWriter>,
        audio: PairedAudio,
    },
}

/// Whether a session waiting for its folder has dropped fragments yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldDrops {
    None,
    Logged,
}

/// The tab videos this host writes, by session id.
pub struct TabVideos {
    calls_dir: PathBuf,
    sessions: HashMap<String, SessionVideo>,
    /// When each session's call started, from its `call_started` on this port. A session
    /// resumed on a new port has none; its call folder exists by then.
    call_starts: HashMap<String, Timestamp>,
    /// Sessions whose capture reported its end; a pending Stop refuses their later fragments.
    ended_captures: HashSet<String>,
}

impl TabVideos {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            calls_dir: data_dir.join(CALLS_FOLDER),
            sessions: HashMap::new(),
            call_starts: HashMap::new(),
            ended_captures: HashSet::new(),
        }
    }

    /// Notes when a session's call started, so its video takes no earlier call's folder.
    pub fn note_call_started(&mut self, session_id: &str, at: Timestamp) {
        self.call_starts.insert(session_id.to_owned(), at);
    }

    /// Writes one fragment unless the session was declined at its start (decision 72), or the
    /// user's Stop holds its frames (`stop_gate`). The extension stops its capture in both cases;
    /// the host refuses here so a late or wrong fragment of such a session never reaches disk. A
    /// refusal also ends the session's open segment. A fragment of a session not judged yet waits:
    /// the tab sends video apart from the events, so it can come before the `call_started` that
    /// judges the session.
    ///
    /// # Errors
    ///
    /// Fails when the outbox cannot be read. The fragment is then not written.
    pub fn take_gated_fragment(
        &mut self,
        outbox: &Outbox,
        frame: &VideoFragmentFrame,
    ) -> Result<(), OutboxError> {
        let is_stopped = stop_gate::is_stopped(
            outbox,
            frame,
            self.ended_captures.contains(&frame.session_id),
        )?;
        match (outbox.session_judgement(&frame.session_id)?, is_stopped) {
            (Some(CallAdmission::Record), false) => self.take_fragment(frame),
            (None, false) => self.hold_unjudged(frame),
            (Some(CallAdmission::Decline), _) | (Some(CallAdmission::Record) | None, true) => {
                if let Some(session) = self.sessions.remove(&frame.session_id) {
                    close(session);
                }
            }
        }
        Ok(())
    }

    /// Holds a fragment of a session whose call start the host has not judged, with the
    /// fragments that wait for a call folder. The first fragment after a `Record` judgement
    /// writes them; a `Decline` drops them.
    fn hold_unjudged(&mut self, frame: &VideoFragmentFrame) {
        let fragment = match decode(frame) {
            Ok(fragment) => fragment,
            Err(error) => return log_lost_fragment(&error),
        };
        let session =
            self.sessions
                .remove(&frame.session_id)
                .unwrap_or(SessionVideo::AwaitingFolder {
                    held: VecDeque::new(),
                    drops: HeldDrops::None,
                });
        let next = match session {
            SessionVideo::AwaitingFolder { held, drops } => {
                let (held, drops) = hold(held, drops, fragment, &TabVideoError::Unjudged);
                SessionVideo::AwaitingFolder { held, drops }
            }
            // A session writes only after its judgement, which is never taken back.
            writing @ SessionVideo::Writing { .. } => writing,
        };
        self.sessions.insert(frame.session_id.clone(), next);
    }

    /// Writes one fragment into its call folder, or holds it until the folder exists. A fault is
    /// logged and the fragment is lost.
    fn take_fragment(&mut self, frame: &VideoFragmentFrame) {
        let fragment = match decode(frame) {
            Ok(fragment) => fragment,
            Err(error) => return log_lost_fragment(&error),
        };
        let session =
            self.sessions
                .remove(&frame.session_id)
                .unwrap_or(SessionVideo::AwaitingFolder {
                    held: VecDeque::new(),
                    drops: HeldDrops::None,
                });
        let folder = FolderWanted {
            calls_dir: &self.calls_dir,
            meeting_code: &frame.meeting_code,
            call_started_at: self.call_starts.get(&frame.session_id).copied(),
        };
        let next = step_fragment(session, &folder, fragment);
        self.sessions.insert(frame.session_id.clone(), next);
    }

    /// Ends the session's open segment when its capture stopped or failed.
    pub fn take_state(&mut self, frame: &VideoStateFrame) {
        match frame.state {
            VideoCaptureState::NeedsClick | VideoCaptureState::Capturing => {
                self.ended_captures.remove(&frame.session_id);
            }
            VideoCaptureState::Stopped | VideoCaptureState::Failed => {
                self.ended_captures.insert(frame.session_id.clone());
                if let Some(session) = self.sessions.remove(&frame.session_id) {
                    close(session);
                }
            }
        }
    }

    /// Ends every open segment. The port closed, so no fragment follows.
    pub fn close_all(&mut self) {
        for (_, session) in self.sessions.drain() {
            close(session);
        }
    }
}

/// One fragment's effect on its session: written, or held while the folder or its audio segment
/// does not exist yet. The folder appearing writes the held fragments first, in order.
fn step_fragment(
    session: SessionVideo,
    folder: &FolderWanted,
    fragment: TabFragment,
) -> SessionVideo {
    match session {
        SessionVideo::Writing {
            mut writer,
            mut audio,
        } => {
            write_logged(&mut writer, audio.current(), &fragment);
            SessionVideo::Writing { writer, audio }
        }
        SessionVideo::AwaitingFolder { mut held, drops } => match open_writer(folder) {
            Ok((mut writer, audio)) => {
                let pairing = audio.opened();
                for early in held.drain(..) {
                    write_logged(&mut writer, pairing, &early);
                }
                write_logged(&mut writer, pairing, &fragment);
                SessionVideo::Writing { writer, audio }
            }
            Err(waiting @ (TabVideoError::NoCallFolder | TabVideoError::NoAudioSegment)) => {
                let (held, drops) = hold(held, drops, fragment, &waiting);
                SessionVideo::AwaitingFolder { held, drops }
            }
            Err(error) => SessionVideo::AwaitingFolder {
                held,
                drops: note_drop(drops, &error),
            },
        },
    }
}

/// Adds a fragment to a waiting session's queue, dropping the oldest when it is full.
fn hold(
    mut held: VecDeque<TabFragment>,
    drops: HeldDrops,
    fragment: TabFragment,
    waiting_for: &TabVideoError,
) -> (VecDeque<TabFragment>, HeldDrops) {
    let mut drops = drops;
    if held.len() == MAX_HELD_FRAGMENTS {
        held.pop_front();
        drops = note_drop(drops, waiting_for);
    }
    held.push_back(fragment);
    (held, drops)
}

/// Logs the first lost fragment of a waiting session only: a folder that never comes, or a code
/// that is no call key, would log every second for the whole call.
fn note_drop(drops: HeldDrops, error: &TabVideoError) -> HeldDrops {
    match drops {
        HeldDrops::None => {
            log_lost_fragment(error);
            HeldDrops::Logged
        }
        HeldDrops::Logged => HeldDrops::Logged,
    }
}

fn write_logged(writer: &mut TabVideoWriter, audio: AudioPairing, fragment: &TabFragment) {
    match writer.write(fragment, audio) {
        Ok(TabFragmentOutcome::Written { .. }) => {}
        // A repeat, a fragment of an ended capture or one from before the audio started.
        Ok(
            TabFragmentOutcome::Repeat
            | TabFragmentOutcome::FromEndedCapture
            | TabFragmentOutcome::StaleClock { .. }
            | TabFragmentOutcome::BeforeSegment,
        ) => tracing::debug!("the writer skipped a tab video fragment"),
        Err(error) => log_lost_fragment(&TabVideoError::Writer(error)),
    }
}

fn log_lost_fragment(error: &TabVideoError) {
    tracing::warn!(
        error.kind = "native_host.tab_video_fragment_lost",
        exception.message = %error,
        "a tab video fragment was not written"
    );
}

fn close(session: SessionVideo) {
    let mut writer = match session {
        SessionVideo::Writing { writer, .. } => writer,
        SessionVideo::AwaitingFolder { held, .. } => {
            // The capture ended before the folder or its audio was ready, so these have no home.
            if !held.is_empty() {
                log_lost_fragment(&TabVideoError::EndedWaiting);
            }
            return;
        }
    };
    if let Err(error) = writer.close_segment(TabSegmentEnd::Stopped) {
        tracing::warn!(
            error.kind = "native_host.tab_video_close_failed",
            exception.message = %error,
            "a tab video segment did not close; launch repair ends it"
        );
    }
}

fn decode(frame: &VideoFragmentFrame) -> Result<TabFragment, TabVideoError> {
    let first_frame_at = stop_gate::first_frame_at(frame)?;
    Ok(TabFragment {
        capture_id: frame.capture_id.clone(),
        part: frame.part,
        codec: frame.codec.video_codec(),
        width_px: frame.width_px,
        height_px: frame.height_px,
        init_segment: STANDARD.decode(&frame.init_base64)?,
        index: frame.index,
        first_frame_at,
        part_clock_offset_ms: frame.part_clock_offset_ms,
        clock_offset_ms: frame.clock_offset_ms,
        duration_ms: frame.duration_ms,
        frame_count: frame.frame_count,
        playback_latency_ms: frame.playback_latency_ms,
        playback_base_latency_ms: frame.playback_base_latency_ms,
        bytes: STANDARD.decode(&frame.bytes_base64)?,
    })
}
