//! A call's video: one window recorded through `ScreenCaptureKit`, encoded in hardware by
//! `VideoToolbox`, and cut by `AVAssetWriter` into 2 s HLS fragments in numbered segments of the call
//! folder, with `video.json`. Every frame carries mach host time, as the audio stems do, so
//! finalize lines the two up. A Meet call's video comes from the lifefs extension's tab capture instead:
//! Chrome muxes the fragments and stamps them with UTC, and `tab_video` writes them into the same
//! layout.
//!
//! The manifest, the segment writer, the tab video writer and repair are portable, so the app
//! repairs video folders on every OS. Capture is macOS only, in `mac`. Unsafe code lives only in `mac::stream`,
//! `mac::encoder` and `mac::muxer`, which define the Objective-C classes the frameworks call back.

use std::path::{Path, PathBuf};
use std::time::Duration;

mod cut;
mod durable;
mod manifest;
mod playlist;
mod repair;
mod tab_video;
mod window_pick;
mod writer;

#[cfg(target_os = "macos")]
pub mod mac;

pub use cut::{VideoCut, VideoFolderCut, run_held_cuts};
pub use manifest::{
    ClockRecord, FragmentRecord, FrameCounts, MANIFEST_FILE_NAME, MANIFEST_SCHEMA_VERSION,
    PartRecord, VideoCodec, VideoGapCause, VideoGapRecord, VideoManifest, VideoRepair,
    VideoSegmentRecord, VideoSegmentState, VideoSource, WindowChangeCause, WindowChangeRecord,
    WindowRecord,
};
pub use playlist::PLAYLIST_FILE_NAME;
pub use repair::{VideoFolderRepair, repair_folder};
pub use tab_video::{
    AudioPairing, FolderAudio, TabFragment, TabFragmentOutcome, TabSegmentEnd, TabVideoWriter,
};
pub use window_pick::{ListedWindow, WindowHint, pick_window};
pub use writer::{FragmentWritten, FrameTime, SegmentSource, SegmentStart, VideoSegmentWriter};

/// The video process's lock file in a call folder. A segment holds it for its whole life, and
/// repair takes it before it reads anything.
pub const LOCK_FILE_NAME: &str = "video.lock";

/// The video process closes its segment within this long of a stop arriving. At a stop the
/// supervisor waits 1 s past this before a kill. A pause or a mid-call close waits less, and the
/// repair after the kill closes the segment.
pub const SEGMENT_CLOSE_LIMIT: Duration = Duration::from_secs(10);

const SEGMENT_FOLDER_SUFFIX: &str = "-video";

/// The message names a file by its generated name only. The folder path holds the call key, the
/// meeting code for Meet, and the message reaches logs. `Debug` and the fields keep the path.
#[derive(Debug, thiserror::Error)]
pub enum VideoWriterError {
    #[error("{}: {source}", file_name(path))]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} is not a valid video manifest: {source}", file_name(path))]
    Manifest {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(
        "{} has schema version {found}; this build reads up to {supported}",
        file_name(path)
    )]
    ManifestVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error("another process holds the call folder for video")]
    FolderBusy { folder: PathBuf },
    #[error("video segment {number} is taken in the call folder: the highest is {highest}")]
    SegmentNumberTaken {
        folder: PathBuf,
        number: u32,
        highest: u32,
    },
    #[error("the call folder's audio record could not be read: {0}")]
    Audio(#[from] stem_writer::StemWriterError),
    #[error("the call folder's user Stop record could not be read: {0}")]
    StopRecord(#[source] stem_writer::StemWriterError),
    #[error("a fragment arrived before its part's init segment")]
    NoPart,
    #[error("the system clock is outside the range a timestamp holds")]
    ClockOutOfRange,
}

/// The last part of `path`, such as `video.json` or `00001.m4s`: a name video-capture made.
fn file_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .map_or(std::borrow::Cow::Borrowed("a file"), |name| {
            name.to_string_lossy()
        })
}

/// The folder of segment `number`, such as `001-video`.
#[must_use]
pub fn segment_folder_name(number: u32) -> String {
    format!("{number:03}{SEGMENT_FOLDER_SUFFIX}")
}

/// The number of a folder named `NNN-video`.
#[must_use]
pub fn segment_number_of_folder(name: &str) -> Option<u32> {
    let digits = name.strip_suffix(SEGMENT_FOLDER_SUFFIX)?;
    let is_number = digits.len() >= 3 && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| digits.parse().ok()).flatten()
}

/// One past the highest video segment number in the folder's `video.json` or its `NNN-video`
/// folders.
///
/// # Errors
///
/// Fails when the folder or `video.json` cannot be read.
pub fn next_segment_number(folder: &Path) -> Result<u32, VideoWriterError> {
    if !folder.exists() {
        return Ok(1);
    }
    let manifest = VideoManifest::load_or_new(folder)?;
    Ok(highest_segment_number(folder, &manifest)? + 1)
}

fn highest_segment_number(
    folder: &Path,
    manifest: &VideoManifest,
) -> Result<u32, VideoWriterError> {
    let listed = manifest
        .segments
        .iter()
        .map(|segment| segment.number)
        .max()
        .unwrap_or(0);
    let on_disk = repair::segment_folders(folder)?
        .keys()
        .copied()
        .max()
        .unwrap_or(0);
    Ok(listed.max(on_disk))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "fragment lengths are a few seconds, far inside u64 nanoseconds"
)]
pub(crate) fn ms_to_ns(ms: f64) -> u64 {
    (ms.max(0.0) * 1e6).round() as u64
}
