//! Meet tab video: the extension's fMP4 fragments go into the call folder the capture supervisor
//! made for the meeting, in the segment files `video_capture::TabVideoWriter` names.
//!
//! The host learns the folder by the supervisor's own rule: `<data_dir>/calls/<meeting
//! code>-<UTC start as YYYYMMDDTHHMMSSZ>/`, the newest one for the code. A video fault is logged
//! and never ends the port, because the port also carries the call's captions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use lifefs_core::{CallKey, SourceKind};
use lifefs_outbox::{Outbox, OutboxError};
use serde::Deserialize;
use ts_rs::TS;
use video_capture::{
    AudioPairing, TabFragment, TabFragmentOutcome, TabSegmentEnd, TabVideoWriter, VideoCodec,
};

/// The folder under the data folder that holds one folder per call, as the desktop names it.
const CALLS_FOLDER: &str = "calls";

/// The length of the `YYYYMMDDTHHMMSSZ` stamp that ends a call folder's name.
const START_STAMP_CHARS: usize = 16;

/// The helper numbers a call folder's audio segments from 1.
const FIRST_AUDIO_SEGMENT: u32 = 1;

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
    #[error("cannot list the calls folder: {0}")]
    ListCalls(#[source] std::io::Error),
    #[error("a base64 field does not decode: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("the first frame time is outside the calendar")]
    FirstFrameTime,
    #[error("the video writer failed: {0}")]
    Writer(#[from] video_capture::VideoWriterError),
}

/// The writer of one session's tab video and the audio it pairs with.
struct SessionVideo {
    writer: TabVideoWriter,
    audio: AudioPairing,
}

/// The tab videos this host writes, by session id.
pub struct TabVideos {
    calls_dir: PathBuf,
    sessions: HashMap<String, SessionVideo>,
}

impl TabVideos {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            calls_dir: data_dir.join(CALLS_FOLDER),
            sessions: HashMap::new(),
        }
    }

    /// Writes one fragment unless Meet is paused or the session got a stop. The extension stops
    /// its capture in both cases; the host refuses here so a late or wrong fragment of a paused
    /// call never reaches disk. A refusal also ends the session's open segment.
    ///
    /// # Errors
    ///
    /// Fails when the outbox cannot be read. The fragment is then not written.
    pub fn take_gated_fragment(
        &mut self,
        outbox: &Outbox,
        frame: &VideoFragmentFrame,
    ) -> Result<(), OutboxError> {
        let is_recorded = !outbox.switch_log()?.is_paused(SourceKind::Meet)
            && outbox.stop_requested_at(&frame.session_id)?.is_none();
        if is_recorded {
            self.take_fragment(frame);
        } else if let Some(session) = self.sessions.remove(&frame.session_id) {
            close(session);
        }
        Ok(())
    }

    /// Writes one fragment into its call folder. A fault is logged and the fragment is lost.
    fn take_fragment(&mut self, frame: &VideoFragmentFrame) {
        match self.write(frame) {
            Ok(TabFragmentOutcome::Written { .. }) => {}
            // A repeat, a fragment of an ended capture or one from before the audio started.
            Ok(
                TabFragmentOutcome::Repeat
                | TabFragmentOutcome::FromEndedCapture
                | TabFragmentOutcome::StaleClock { .. }
                | TabFragmentOutcome::BeforeSegment,
            ) => tracing::debug!("the writer skipped a tab video fragment"),
            Err(error) => log_lost_fragment(&error),
        }
    }

    /// Ends the session's open segment when its capture stopped or failed.
    pub fn take_state(&mut self, frame: &VideoStateFrame) {
        match frame.state {
            VideoCaptureState::NeedsClick | VideoCaptureState::Capturing => {}
            VideoCaptureState::Stopped | VideoCaptureState::Failed => {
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

    fn write(&mut self, frame: &VideoFragmentFrame) -> Result<TabFragmentOutcome, TabVideoError> {
        let fragment = decode(frame)?;
        let session = match self.sessions.entry(frame.session_id.clone()) {
            std::collections::hash_map::Entry::Occupied(held) => held.into_mut(),
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(open_session(&self.calls_dir, &frame.meeting_code)?)
            }
        };
        Ok(session.writer.write(&fragment, session.audio)?)
    }
}

fn log_lost_fragment(error: &TabVideoError) {
    tracing::warn!(
        error.kind = "native_host.tab_video_fragment_lost",
        exception.message = %error,
        "a tab video fragment was not written"
    );
}

fn close(mut session: SessionVideo) {
    if let Err(error) = session.writer.close_segment(TabSegmentEnd::Stopped) {
        tracing::warn!(
            error.kind = "native_host.tab_video_close_failed",
            exception.message = %error,
            "a tab video segment did not close; launch repair ends it"
        );
    }
}

fn open_session(calls_dir: &Path, meeting_code: &str) -> Result<SessionVideo, TabVideoError> {
    // The code becomes a path part, so it passes the same check as the supervisor's call key.
    let call_key = CallKey::parse(meeting_code).map_err(|_| TabVideoError::MeetingCode)?;
    let (folder, started_at) = newest_call_folder(calls_dir, call_key.as_str())?;
    Ok(SessionVideo {
        writer: TabVideoWriter::new(&folder, call_key.as_str()),
        audio: AudioPairing {
            segment: FIRST_AUDIO_SEGMENT,
            sleep_count: 0,
            awake_since: started_at,
        },
    })
}

/// The newest folder named `<call_key>-<start stamp>`, with the start the stamp names.
fn newest_call_folder(
    calls_dir: &Path,
    call_key: &str,
) -> Result<(PathBuf, Timestamp), TabVideoError> {
    let prefix = format!("{call_key}-");
    let mut newest: Option<(String, Timestamp)> = None;
    for entry in std::fs::read_dir(calls_dir).map_err(TabVideoError::ListCalls)? {
        let name = entry.map_err(TabVideoError::ListCalls)?.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(started_at) = name.strip_prefix(&prefix).and_then(start_of_stamp) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(_, at)| started_at > *at) {
            newest = Some((name.to_owned(), started_at));
        }
    }
    newest
        .map(|(name, started_at)| (calls_dir.join(name), started_at))
        .ok_or(TabVideoError::NoCallFolder)
}

/// Reads `YYYYMMDDTHHMMSSZ`. Any other text is not a call folder's stamp.
fn start_of_stamp(stamp: &str) -> Option<Timestamp> {
    if stamp.len() != START_STAMP_CHARS || !stamp.is_ascii() {
        return None;
    }
    let iso = format!(
        "{}-{}-{}T{}:{}:{}Z",
        stamp.get(0..4)?,
        stamp.get(4..6)?,
        stamp.get(6..8)?,
        stamp.get(9..11)?,
        stamp.get(11..13)?,
        stamp.get(13..15)?,
    );
    iso.parse().ok()
}

fn decode(frame: &VideoFragmentFrame) -> Result<TabFragment, TabVideoError> {
    // The browser sends fractional milliseconds; the writer keeps microseconds.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a UTC time in microseconds fits i64 for the next 290000 years"
    )]
    let first_frame_us = (frame.first_frame_utc_ms * 1000.0).round() as i64;
    let first_frame_at =
        Timestamp::from_microsecond(first_frame_us).map_err(|_| TabVideoError::FirstFrameTime)?;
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
