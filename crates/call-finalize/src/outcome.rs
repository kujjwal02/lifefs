//! What one finalize run of a call folder did, and which inputs it left out. The finalize record
//! stores the skip list, so these types are part of the record's layout.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What one run under the folder lock did.
#[derive(Debug, Clone)]
pub(crate) enum FinalizeOutcome {
    /// No video segment and no stem could be placed, so there is no `call.mp4` to write.
    NoMedia {
        skipped: Vec<SkippedInput>,
    },
    Written(Mp4Summary),
    /// A manifest, a stem or a fragment could not be read, or `AVFoundation` refused the file.
    /// The folder's finalize record keeps the message, so the launch run does not retry it
    /// until a manifest changes.
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct Mp4Summary {
    pub file: PathBuf,
    pub length_ms: f64,
    pub skipped: Vec<SkippedInput>,
    pub written_video: Vec<WrittenVideoPart>,
}

/// The frames the mux appended to `call.mp4` from one placed video part, on the call timeline.
/// The release pass compares it with the part's planned span: a reader that ends a part early
/// without failing leaves a short span, and the part's fragments are then the only copy of the
/// rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WrittenVideoPart {
    pub(crate) segment: u32,
    pub(crate) part: u32,
    pub(crate) first_pts_ns: u64,
    pub(crate) last_pts_ns: u64,
    /// Where the last frame stops showing.
    pub(crate) end_ns: u64,
    pub(crate) frame_count: u64,
    pub(crate) encoding: PartEncoding,
}

/// How a part's frames reached `call.mp4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PartEncoding {
    /// As the capture encoded them.
    Copied,
    /// Decoded, letterboxed into the largest part's size and encoded again, since the part's codec
    /// or size differs. `call.mp4` holds a lossy copy, so the part's fragments are the only
    /// copy of the frames as captured.
    ReEncoded,
}

/// A track of one segment that `call.mp4` leaves out.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SkippedInput {
    pub segment: u32,
    pub track: InputTrack,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputTrack {
    Video,
    Mic,
    Remote,
}

impl From<stem_timing::Stem> for InputTrack {
    fn from(stem: stem_timing::Stem) -> Self {
        match stem {
            stem_timing::Stem::Mic => Self::Mic,
            stem_timing::Stem::Remote => Self::Remote,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// A writer still records it, or died and repair has not run yet.
    StillOpen,
    /// Repair rebuilt it from its files alone, so no clock reading places it.
    NoClock,
    /// It holds no frame or no sample.
    Empty,
    /// A fragment names a part the segment has no record of, so no init segment decodes it.
    NoPartRecord,
}
