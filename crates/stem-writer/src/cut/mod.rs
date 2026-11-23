//! The cut at a user Stop (decision 101): every stem file of a call folder ends at the Stop, so
//! no step that reads the folder (speech to text, the mix, diarization, the archive) gets audio
//! recorded after it. The app holds the cut in the folder (`held.rs`). It runs when no writer
//! holds the folder: after the helper closed the segment, or at the next repair, which every
//! reader of the folder runs first. It repairs the folder first so each header matches its file.
//!
//! A file position maps to UTC linearly from the stem's `started_at`, the same mapping that
//! dates the transcript windows. A gap under 70 ms is not filled, so a file can run behind host
//! time and keep up to the sum of those gaps from after the Stop; a file that runs ahead loses a little from
//! before it. A stem with no `started_at` has no wall time to cut at and is left as it is.

mod held;

use std::fs::File;
use std::path::Path;

use jiff::Timestamp;

pub use held::{CUTS_FILE_NAME, HeldCut, close_held_cuts, hold_cut};

use crate::folder_lock::FolderLock;
use crate::manifest::{AudioManifest, StemCut, StemRecord};
use crate::repair::{cap_positions, last_host_time, repair_locked, write_header};
use crate::wav::{BYTES_PER_SAMPLE, HEADER_BYTES, data_bytes};
use crate::{LOCK_FILE_NAME, MANIFEST_FILE_NAME, OUTPUT_RATE_HZ, StemWriterError};

/// What running the held cuts did to one call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderCut {
    /// Another process holds the folder's lock: a helper records there, or a repair runs.
    Busy,
    /// No cut is held, or every stem already ends at its cut.
    Clean,
    /// At least one stem file was cut.
    Cut,
}

/// Repairs `folder` and runs every cut held for it. A second run finds nothing to cut.
///
/// # Errors
///
/// Fails when the folder, its lock, `audio.json` or `stop_cuts.json` cannot be read or stored,
/// or a stem file cannot be cut. A stem cut before the failure stays cut; the next run cuts the
/// rest.
pub fn run_held_cuts(folder: &Path) -> Result<FolderCut, StemWriterError> {
    // Most closes hold no cut, and need no repair here.
    if held::held_cuts(folder)?.is_empty() {
        return Ok(FolderCut::Clean);
    }
    let Some(_lock) = FolderLock::try_take(folder, LOCK_FILE_NAME)? else {
        return Ok(FolderCut::Busy);
    };
    repair_locked(folder)?;
    run_held_cuts_locked(folder)
}

/// Runs every cut held for `folder`. The caller holds its lock and repaired it.
pub(crate) fn run_held_cuts_locked(folder: &Path) -> Result<FolderCut, StemWriterError> {
    let cuts = held::held_cuts(folder)?;
    if cuts.is_empty() || !folder.join(MANIFEST_FILE_NAME).exists() {
        return Ok(FolderCut::Clean);
    }
    let mut manifest = AudioManifest::load(folder)?;
    let mut is_changed = false;
    for segment in &mut manifest.segments {
        for record in &mut segment.stems {
            let ats: Vec<Timestamp> = cuts
                .iter()
                .filter(|cut| applies_to(cut, record))
                .map(|cut| cut.at)
                .collect();
            for at in ats {
                is_changed |= cut_stem(folder, segment.number, record, at)?;
            }
        }
    }
    if !is_changed {
        return Ok(FolderCut::Clean);
    }
    manifest.store(folder)?;
    Ok(FolderCut::Cut)
}

/// A cut ends each stem that started before its capture closed: a later stem is a resume's.
fn applies_to(cut: &HeldCut, record: &StemRecord) -> bool {
    match (record.started_at, cut.closed_at) {
        (Some(started_at), Some(closed_at)) => started_at < closed_at,
        (Some(_), None) => true,
        (None, Some(_) | None) => false,
    }
}

/// Ends one stem file at `at`. Returns whether it changed the file and its record.
fn cut_stem(
    folder: &Path,
    number: u32,
    record: &mut StemRecord,
    at: Timestamp,
) -> Result<bool, StemWriterError> {
    let Some(started_at) = record.started_at else {
        return Ok(false);
    };
    let kept_by_time = samples_before(started_at, at);
    let path = folder.join(&record.file);
    let mut file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(source.into()),
    };
    let header_bytes = u64::from(HEADER_BYTES);
    let file_samples =
        file.metadata()?.len().saturating_sub(header_bytes) / u64::from(BYTES_PER_SAMPLE);
    // `audio.json` may still count samples a cut that failed before storing it removed.
    if file_samples.max(record.samples_written) <= kept_by_time {
        return Ok(false);
    }
    // A file shorter than the Stop keeps its length: the cut never adds a sample.
    let kept = kept_by_time.min(file_samples);
    let dropped = file_samples - kept;
    // The header first: it counts the kept samples only, so a file whose truncation then fails
    // still plays to the Stop.
    write_header(&mut file, data_bytes(kept).ok_or(StemWriterError::WavFull)?)?;
    file.set_len(header_bytes + kept * u64::from(BYTES_PER_SAMPLE))?;
    file.sync_all()?;
    record.last_host_time_ns = last_host_time(record, kept);
    record.samples_written = kept;
    cap_positions(record, kept, &mut Vec::new());
    let samples_dropped = record.cut.map_or(0, |cut| cut.samples_dropped) + dropped;
    record.cut = Some(StemCut {
        at,
        samples_dropped,
    });
    tracing::info!(
        file.path = %record.file,
        segment.number = number,
        capture.stem = %record.stem,
        cut.samples_dropped = dropped,
        "stem.cut_at_stop"
    );
    Ok(true)
}

/// The whole samples a stem that started at `started_at` holds before `at`.
fn samples_before(started_at: Timestamp, at: Timestamp) -> u64 {
    let before = at.duration_since(started_at);
    if before.is_negative() {
        return 0;
    }
    let before_ns = u128::try_from(before.as_nanos()).unwrap_or(0);
    let samples = before_ns * u128::from(OUTPUT_RATE_HZ) / 1_000_000_000;
    u64::try_from(samples).unwrap_or(u64::MAX)
}
