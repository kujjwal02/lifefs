//! The frames the extension sends about a Meet tab's video: its fMP4 fragments and its capture
//! state changes.

use serde::Deserialize;
use ts_rs::TS;
use video_capture::VideoCodec;

/// The codec of a fragment, as the offscreen document names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FragmentCodec {
    Hevc,
    H264,
}

impl FragmentCodec {
    pub(super) const fn video_codec(self) -> VideoCodec {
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
