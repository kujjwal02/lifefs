//! Writes a call's stems as numbered segments in its call folder: `NNN-mic.wav` and
//! `NNN-remote.wav`, 16 kHz mono 16-bit, plus `audio.json`. Each buffer lands at its host time,
//! so the stems line up with each other and with UTC. Knows nothing about the capture crate: the
//! helper hands it stamps and samples.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use stem_timing::{Stem, UtcAnchor};

mod folder_lock;
mod manifest;
mod repair;
mod segment;
mod track;
mod wav;

pub use manifest::{
    AheadRecord, AudioManifest, ClockRecord, DeviceRecord, GapCause, GapRecord, MANIFEST_FILE_NAME,
    MANIFEST_SCHEMA_VERSION, RateRecord, SegmentRecord, SegmentRepair, SegmentState, StemFix,
    StemRecord, StemRepair,
};
pub use repair::{FolderRepair, repair_folder, repair_under_lock};
pub use segment::{ClockReader, Segment, SegmentEvent, SegmentReport};
pub use track::StemProgress;
pub use wav::{OutputLevel, SILENCE_DBFS, STEM_WAV_HEADER_BYTES, stem_wav_header};

use crate::folder_lock::FolderLock;

/// The rate of every stem file.
pub const OUTPUT_RATE_HZ: u32 = 16_000;

/// How often the samples, then the headers, are fsynced. After a power cut or a kernel panic a
/// header is at most this stale, and the loss stays under 5 s once the caller's drain step and
/// the resampler's buffering are added. After a kill -9 the page cache still holds every
/// written sample, and repair rebuilds the header from the file length.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(4_500);

/// A WAV's sizes are u32 byte counts, so a 16 kHz 16-bit file holds at most 37.3 hours. The
/// writer moves to the next segment at 24 hours, far from that limit and under 2.8 GB a file.
pub const SEGMENT_SAMPLE_LIMIT: u64 = 24 * 3_600 * OUTPUT_RATE_HZ as u64;

/// The audio process's lock file in a call folder. A segment holds it for its whole life, and
/// repair takes it before it reads anything.
pub const LOCK_FILE_NAME: &str = "audio.lock";

/// How long a segment start waits for the folder's lock. A helper whose app died holds it until
/// its segment closes: 102 ms after its stdin closed, as measured. A repair holds it for
/// milliseconds. The rest is headroom for a slow disk.
const LOCK_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum StemWriterError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} reached the WAV size limit", path.display())]
    WavFull { path: PathBuf },
    #[error("could not read or write {}: {source}", path.display())]
    Manifest {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{} has schema_version {found}; this build reads up to {supported}", path.display())]
    ManifestVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error(
        "segment {number} cannot start in {}: segment {highest} already exists there",
        folder.display()
    )]
    SegmentNumberTaken {
        folder: PathBuf,
        number: u32,
        highest: u32,
    },
    #[error("{} is in use by another process", folder.display())]
    FolderBusy { folder: PathBuf },
    #[error("{} does not start with this writer's WAV header; repair left it as it is", path.display())]
    NotOwnWav { path: PathBuf },
    #[error("the {stem} stem reports an input rate of 0 Hz")]
    ZeroRate { stem: Stem },
    #[error("could not set up a resampler from {rate_hz} Hz: {source}")]
    ResamplerSetup {
        rate_hz: u32,
        #[source]
        source: rubato::ResamplerConstructionError,
    },
    #[error("the resampler failed: {source}")]
    Resample {
        #[source]
        source: rubato::ResampleError,
    },
    #[error("a resampler buffer has the wrong size: {source}")]
    BufferShape {
        #[source]
        source: rubato::audioadapter_buffers::SizeError,
    },
    #[error("the {stem} stem is already in segment {number}")]
    StemAlreadyAdded { stem: Stem, number: u32 },
    #[error("the {stem} stem was never added to segment {number}")]
    StemMissing { stem: Stem, number: u32 },
    #[error("the clock reading is outside the supported time range")]
    ClockOutOfRange,
}

impl SegmentRecord {
    /// Host time of a position in one of this segment's stem files.
    #[must_use]
    pub fn host_time_at(&self, stem: Stem, file_ms: f64) -> Option<u64> {
        self.stems
            .iter()
            .find(|record| record.stem == stem)?
            .host_time_at(file_ms)
    }
}

/// One past the highest segment number in the folder's `audio.json` or in any stem file name.
/// Video's files do not count. The supervisor takes audio's next number from its segment rows and
/// from this. Video takes the higher of audio's number and its own next free one.
///
/// # Errors
///
/// Fails when the folder or its manifest cannot be read.
pub fn next_segment_number(folder: &Path) -> Result<u32, StemWriterError> {
    if !folder.exists() {
        return Ok(1);
    }
    let manifest = AudioManifest::load_or_new(folder)?;
    Ok(highest_segment_number(folder, &manifest)? + 1)
}

/// The file name of one stem of segment `number`, such as `001-mic.wav`.
#[must_use]
pub fn stem_file_name(number: u32, stem: Stem) -> String {
    format!("{number:03}-{stem}.wav")
}

/// Creates the call folder and takes its lock, waiting up to `LOCK_WAIT` for another holder.
fn lock_folder(folder: &Path) -> Result<FolderLock, StemWriterError> {
    std::fs::create_dir_all(folder).map_err(|source| StemWriterError::Io {
        path: folder.to_owned(),
        source,
    })?;
    FolderLock::take_within(folder, LOCK_FILE_NAME, LOCK_WAIT)
        .map_err(|source| StemWriterError::Io {
            path: folder.join(LOCK_FILE_NAME),
            source,
        })?
        .ok_or_else(|| StemWriterError::FolderBusy {
            folder: folder.to_owned(),
        })
}

fn clock_record(clock: UtcAnchor, utc: Timestamp) -> ClockRecord {
    ClockRecord {
        host_time_ns: clock.host_time_ns,
        utc,
        read_gap_ns: clock.read_gap_ns,
    }
}

fn utc_timestamp(utc: SystemTime) -> Result<Timestamp, StemWriterError> {
    Timestamp::try_from(utc).map_err(|_| StemWriterError::ClockOutOfRange)
}

/// The highest segment number in the manifest or in any `NNN-*` name in the folder. A file whose
/// segment never reached the manifest still counts, so it is never overwritten.
fn highest_segment_number(folder: &Path, manifest: &AudioManifest) -> Result<u32, StemWriterError> {
    let io_error = |source| StemWriterError::Io {
        path: folder.to_owned(),
        source,
    };
    let mut highest = manifest
        .segments
        .iter()
        .map(|segment| segment.number)
        .max()
        .unwrap_or(0);
    for entry in std::fs::read_dir(folder).map_err(io_error)? {
        let name = entry.map_err(io_error)?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // Only stem files count. The video process starts the same number at the same moment, so
        // its `NNN-video` folder must not make the number look taken.
        if let Some(number) = segment_number_of(name)
            && Stem::ALL
                .into_iter()
                .any(|stem| stem_file_name(number, stem) == name)
        {
            highest = highest.max(number);
        }
    }
    Ok(highest)
}

/// The segment number of a file named `NNN-...`: three or more digits, then a dash.
pub(crate) fn segment_number_of(file_name: &str) -> Option<u32> {
    let (prefix, _) = file_name.split_once('-')?;
    let is_number = prefix.len() >= 3 && prefix.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| prefix.parse().ok()).flatten()
}
