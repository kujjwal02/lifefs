//! The cut at a user Stop (decision 101): every stem file of a call folder ends at the Stop, so
//! no step that reads the folder (speech to text, the mix, diarization, the archive) gets audio
//! recorded after it. The cut runs when no writer holds the folder, after the helper closed the
//! segment, and repairs the folder first so each header matches its file.
//!
//! A file position maps to UTC linearly from the stem's `started_at`, the same mapping that
//! dates the transcript windows. A file that runs ahead of host time therefore loses a little
//! audio from before the Stop, never keeps audio from after it. A stem with no `started_at`
//! has no wall time to cut at and is left as it is.

use std::fs::File;
use std::path::Path;

use jiff::Timestamp;
use serde::Serialize;

use crate::folder_lock::FolderLock;
use crate::manifest::{AudioManifest, StemCut, StemRecord};
use crate::repair::{cap_positions, last_host_time, repair_locked, write_header};
use crate::wav::{BYTES_PER_SAMPLE, HEADER_BYTES, data_bytes};
use crate::{LOCK_FILE_NAME, MANIFEST_FILE_NAME, OUTPUT_RATE_HZ, StemWriterError};

/// What a cut did to one call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FolderCut {
    /// Another process holds the folder's lock: a helper records there.
    Busy,
    /// Every stem ended at or before the Stop already, or the folder holds no stems.
    Clean,
    Cut {
        samples_dropped: u64,
    },
}

/// Ends every stem file in `folder` at `at`. A second run with the same or a later `at` finds
/// nothing to cut.
///
/// # Errors
///
/// Fails when the folder, its lock or `audio.json` cannot be read or stored, or a stem file
/// cannot be cut. A stem cut before the failure stays cut, and `audio.json` lists the stems
/// cut so far only when it was stored; the next run cuts the rest.
pub fn cut_folder_after(folder: &Path, at: Timestamp) -> Result<FolderCut, StemWriterError> {
    let Some(_lock) = FolderLock::try_take(folder, LOCK_FILE_NAME)? else {
        return Ok(FolderCut::Busy);
    };
    if !folder.join(MANIFEST_FILE_NAME).exists() {
        return Ok(FolderCut::Clean);
    }
    repair_locked(folder)?;
    let mut manifest = AudioManifest::load(folder)?;
    let mut samples_dropped: u64 = 0;
    let mut is_changed = false;
    for segment in &mut manifest.segments {
        for record in &mut segment.stems {
            if let Some(dropped) = cut_stem(folder, segment.number, record, at)? {
                samples_dropped += dropped;
                is_changed = true;
            }
        }
    }
    if !is_changed {
        return Ok(FolderCut::Clean);
    }
    manifest.store(folder)?;
    Ok(FolderCut::Cut { samples_dropped })
}

/// Ends one stem file at `at`. Returns the samples it dropped from the file, or `None` when the
/// file and its record already end there.
fn cut_stem(
    folder: &Path,
    number: u32,
    record: &mut StemRecord,
    at: Timestamp,
) -> Result<Option<u64>, StemWriterError> {
    let Some(started_at) = record.started_at else {
        return Ok(None);
    };
    let kept_by_time = samples_before(started_at, at);
    let path = folder.join(&record.file);
    let mut file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(source.into()),
    };
    let header_bytes = u64::from(HEADER_BYTES);
    let file_samples =
        file.metadata()?.len().saturating_sub(header_bytes) / u64::from(BYTES_PER_SAMPLE);
    // `audio.json` may still count samples a cut that failed before storing it removed.
    if file_samples.max(record.samples_written) <= kept_by_time {
        return Ok(None);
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
    Ok(Some(dropped))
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
