//! A call folder's stem segments, cut into the 5-minute windows the server merges by.
//!
//! Stems stay as the 16 kHz WAV segments the capture helper wrote. A mic window reads the
//! segment's clean mic stem while it is fresh. A window is a stretch of one segment file, so its
//! first sample has a wall time: the stem's start in that segment plus the window's offset.

use std::path::{Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::TRANSCRIPT_WINDOW_MS;
use stem_writer::{AudioManifest, MANIFEST_FILE_NAME, OUTPUT_RATE_HZ, STEM_WAV_HEADER_BYTES};

use crate::error::DesktopJobError;

const BYTES_PER_SAMPLE: u64 = 2;
const WINDOW_SAMPLES: u64 = TRANSCRIPT_WINDOW_MS as u64 * OUTPUT_RATE_HZ as u64 / 1_000;

/// One 5-minute window of one stem: a stretch of one segment file.
#[derive(Debug, Clone)]
pub(crate) struct StemWindow {
    pub stem: stem_timing::Stem,
    /// Counts the capture's windows from 0 across its segments. Both stems of a segment share
    /// their window numbers.
    pub window: u32,
    /// UTC wall time of the window's first sample.
    pub window_started_at: Timestamp,
    pub wav_path: PathBuf,
    pub start_sample: u64,
    pub sample_count: u64,
}

impl StemWindow {
    /// UTC wall time of the end of the window's last sample.
    pub(crate) fn ended_at(&self) -> Timestamp {
        let length_ms = self.sample_count * 1_000 / u64::from(OUTPUT_RATE_HZ);
        let length = SignedDuration::from_millis(i64::try_from(length_ms).unwrap_or(i64::MAX));
        self.window_started_at
            .checked_add(length)
            .unwrap_or(self.window_started_at)
    }
}

/// Every window of every stem in `folder`, in segment order. A folder with no `audio.json`
/// holds video alone and has no window.
///
/// # Errors
///
/// Returns `Stems` when `audio.json` is unreadable, `ReadFile` when a stem file it lists
/// cannot be measured, or `Finalize` when the clean mic stem or its record cannot be looked up.
pub(crate) fn call_windows(folder: &Path) -> Result<Vec<StemWindow>, DesktopJobError> {
    stem_windows(folder).map(|stems| stems.windows)
}

/// Whether `folder` still holds stems to hear: a purge deletes them, and a video-only call has
/// none. A stem file `audio.json` lists and the folder lacks counts as gone.
///
/// # Errors
///
/// Returns `Stems` when `audio.json` is unreadable, or `ReadFile` when it cannot be looked up.
pub(crate) fn has_stems(folder: &Path) -> Result<bool, DesktopJobError> {
    match call_windows(folder) {
        Ok(windows) => Ok(!windows.is_empty()),
        Err(DesktopJobError::ReadFile { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// The windows of a call folder, and the stems that have none because no buffer was stamped.
struct StemWindows {
    windows: Vec<StemWindow>,
    unstamped: Vec<(u32, stem_timing::Stem)>,
}

fn stem_windows(folder: &Path) -> Result<StemWindows, DesktopJobError> {
    let mut stems = StemWindows {
        windows: Vec::new(),
        unstamped: Vec::new(),
    };
    let manifest_path = folder.join(MANIFEST_FILE_NAME);
    match std::fs::symlink_metadata(&manifest_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(stems),
        Err(source) => {
            return Err(DesktopJobError::ReadFile {
                path: manifest_path,
                source,
            });
        }
    }
    let mut manifest = AudioManifest::load(folder)?;
    manifest.segments.sort_by_key(|segment| segment.number);
    let mut segment_first_window: u32 = 0;
    for segment in &manifest.segments {
        let mut segment_window_count: u32 = 0;
        for stem_record in &segment.stems {
            // A stem with no stamped buffer holds no audio to place on the wall clock.
            let Some(stem_started_at) = stem_record.started_at else {
                stems.unstamped.push((segment.number, stem_record.stem));
                continue;
            };
            // The clean mic stem has the raw stem's samples, so the windows are the same.
            let wav_path = call_finalize::stem_file_to_read(folder, segment, stem_record)?;
            let file_samples = file_sample_count(&wav_path)?;
            let stem_window_count =
                u32::try_from(file_samples.div_ceil(WINDOW_SAMPLES)).unwrap_or(u32::MAX);
            for window_in_segment in 0..stem_window_count {
                let start_sample = u64::from(window_in_segment) * WINDOW_SAMPLES;
                let offset_ms = i64::from(window_in_segment) * i64::from(TRANSCRIPT_WINDOW_MS);
                let window_started_at = stem_started_at
                    .checked_add(SignedDuration::from_millis(offset_ms))
                    .unwrap_or(stem_started_at);
                stems.windows.push(StemWindow {
                    stem: stem_record.stem,
                    window: segment_first_window.saturating_add(window_in_segment),
                    window_started_at,
                    wav_path: wav_path.clone(),
                    start_sample,
                    sample_count: WINDOW_SAMPLES.min(file_samples - start_sample),
                });
            }
            segment_window_count = segment_window_count.max(stem_window_count);
        }
        segment_first_window = segment_first_window.saturating_add(segment_window_count);
    }
    Ok(stems)
}

/// Whole samples in the file past its header. The file length counts them even when the
/// writer died before its last header sync.
fn file_sample_count(wav_path: &Path) -> Result<u64, DesktopJobError> {
    let file_bytes = std::fs::metadata(wav_path)
        .map_err(|source| DesktopJobError::ReadFile {
            path: wav_path.to_path_buf(),
            source,
        })?
        .len();
    Ok(file_bytes.saturating_sub(u64::from(STEM_WAV_HEADER_BYTES)) / BYTES_PER_SAMPLE)
}

/// The wall-clock stretch of a capture. A run that starts over reads the same two times, so a
/// line whose id holds one of them keeps its id.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CaptureSpan {
    /// UTC wall time of the capture's first sample or frame.
    pub started_at: Timestamp,
    /// UTC wall time of the end of the capture's last sample or frame.
    pub ended_at: Timestamp,
}

/// The span of the capture in `folder`: from the stems' sample times when a stem is stamped,
/// else from the finalize plan, which places the video too. A video-only call then still gets
/// its `call.mp4`, its archive and an empty transcript.
///
/// # Errors
///
/// Returns what `call_windows` returns, `Finalize` when the plan cannot read a manifest, or
/// `NoMedia` when the folder holds nothing with a wall time.
pub(crate) fn capture_span(folder: &Path) -> Result<CaptureSpan, DesktopJobError> {
    let stems = stem_windows(folder)?;
    for (segment_number, stem) in &stems.unstamped {
        log_unstamped_stem(*segment_number, *stem);
    }
    let started_at = stems
        .windows
        .iter()
        .map(|window| window.window_started_at)
        .min();
    let ended_at = stems.windows.iter().map(StemWindow::ended_at).max();
    if let (Some(started_at), Some(ended_at)) = (started_at, ended_at) {
        return Ok(CaptureSpan {
            started_at,
            ended_at,
        });
    }
    let timeline = call_finalize::plan_folder(folder)?;
    let Some(started_at) = timeline.started_at else {
        return Err(DesktopJobError::NoMedia {
            folder: folder.to_path_buf(),
        });
    };
    let length = SignedDuration::from_nanos(i64::try_from(timeline.length_ns).unwrap_or(i64::MAX));
    Ok(CaptureSpan {
        started_at,
        ended_at: started_at.checked_add(length).unwrap_or(started_at),
    })
}

fn log_unstamped_stem(segment_number: u32, stem: stem_timing::Stem) {
    tracing::warn!(
        segment.number = segment_number,
        capture.stem = match stem {
            stem_timing::Stem::Mic => "mic",
            stem_timing::Stem::Remote => "remote",
        },
        "a stem has no stamped buffer; its audio has no wall time and is not transcribed"
    );
}
