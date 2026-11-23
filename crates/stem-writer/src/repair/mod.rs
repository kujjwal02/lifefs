//! Repair of segments whose writer died before closing them. After a `kill -9` or a crash the
//! page cache still holds every sample the writer handed the OS, but the header counts only the
//! samples at the last checkpoint and `audio.json` still says `open`.
//!
//! Repair rebuilds each stem's header from the file length, cutting a partial trailing sample,
//! and marks the segment `recovered`. It never appends a sample and never hands a file back to a
//! writer: the next recording in the folder takes the next segment number. It runs under the
//! folder's lock, so it skips a folder whose writer is alive. A second run finds nothing left to
//! do. A stem file it cannot repair is left as it was and listed as skipped, with the reason;
//! the folder's other stems are still repaired.

use std::collections::BTreeMap;
use std::path::Path;

use jiff::Timestamp;
use lifefs_core::Platform;
use serde::Serialize;
use stem_timing::{Stem, StemLosses};

use crate::folder_lock::FolderLock;
use crate::manifest::{AudioManifest, SegmentRecord, SegmentRepair, SegmentState, StemRecord};
use crate::{LOCK_FILE_NAME, OUTPUT_RATE_HZ, StemWriterError, stem_file_name};

mod stem_file;

use stem_file::repair_or_skip;
pub(crate) use stem_file::{cap_positions, last_host_time, write_header};

/// What repair found in one call folder.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FolderRepair {
    /// Another process holds the folder's lock: its helper is recording there.
    Busy,
    /// Every segment was already closed or recovered.
    Clean,
    /// The segments repair recovered, as `audio.json` now lists them.
    Repaired { segments: Vec<SegmentRecord> },
}

/// Repairs one call folder, unless its writer is alive, then runs the user Stops' cuts held for
/// it ([`crate::hold_cut`]).
///
/// # Errors
///
/// Fails when the folder or its lock cannot be read, or `audio.json` is unreadable, from a newer
/// schema or cannot be stored. Then `audio.json` stays as it was, so the next run tries again. A
/// stem file that cannot be repaired does not fail the folder: it is listed as skipped.
pub fn repair_folder(folder: &Path) -> Result<FolderRepair, StemWriterError> {
    let lock = FolderLock::try_take(folder, LOCK_FILE_NAME)?;
    let Some(_lock) = lock else {
        tracing::info!("repair.folder_busy");
        return Ok(FolderRepair::Busy);
    };
    repair_and_cut(folder)
}

/// Repairs one call folder whose lock the caller already holds, such as a step that waited for
/// the writer to let go. `_lock` must be the folder's `LOCK_FILE_NAME` lock.
///
/// # Errors
///
/// As `repair_folder`.
pub fn repair_under_lock(
    folder: &Path,
    _lock: &FolderLock,
) -> Result<FolderRepair, StemWriterError> {
    repair_and_cut(folder)
}

/// Repairs the folder, then runs the user Stops' cuts held for it, so every reader that repairs
/// first reads no audio from after a Stop. The caller holds its lock.
fn repair_and_cut(folder: &Path) -> Result<FolderRepair, StemWriterError> {
    let repaired = repair_locked(folder)?;
    crate::cut::run_held_cuts_locked(folder)?;
    Ok(repaired)
}

/// Repairs the folder. The caller holds its lock.
pub(crate) fn repair_locked(folder: &Path) -> Result<FolderRepair, StemWriterError> {
    let mut manifest = AudioManifest::load_or_new(folder)?;
    let files = stem_files(folder)?;
    let repaired_at = Timestamp::now();
    let mut repaired_numbers = repair_open_segments(folder, &mut manifest, &files, repaired_at);
    repaired_numbers.extend(recover_unlisted_segments(
        folder,
        &mut manifest,
        &files,
        repaired_at,
    ));

    if repaired_numbers.is_empty() {
        return Ok(FolderRepair::Clean);
    }
    manifest.segments.sort_by_key(|segment| segment.number);
    manifest.store(folder)?;
    let segments: Vec<SegmentRecord> = manifest
        .segments
        .into_iter()
        .filter(|segment| repaired_numbers.contains(&segment.number))
        .collect();
    for segment in &segments {
        tracing::info!(
            segment.number = segment.number,
            repair.is_rebuilt_from_files = segment
                .repair
                .is_some_and(|repair| repair.is_rebuilt_from_files),
            "segment.recovered"
        );
    }
    Ok(FolderRepair::Repaired { segments })
}

/// Repairs each stem of every segment `audio.json` lists as open, and returns the numbers of
/// the segments it recovered.
fn repair_open_segments(
    folder: &Path,
    manifest: &mut AudioManifest,
    files: &BTreeMap<u32, Vec<(Stem, String)>>,
    repaired_at: Timestamp,
) -> Vec<u32> {
    let mut repaired_numbers = Vec::new();
    for segment in manifest
        .segments
        .iter_mut()
        .filter(|segment| segment.state == SegmentState::Open)
    {
        let mut skipped_count = 0;
        for record in &mut segment.stems {
            skipped_count += usize::from(!repair_or_skip(folder, segment.number, record, true));
        }
        // The writer creates a file, then lists it; a death between the two leaves it unlisted.
        for &(stem, ref file) in files.get(&segment.number).into_iter().flatten() {
            if !segment.stems.iter().any(|record| record.stem == stem) {
                let mut record = unlisted_stem(stem, file.clone());
                skipped_count +=
                    usize::from(!repair_or_skip(folder, segment.number, &mut record, false));
                segment.stems.push(record);
            }
        }
        // A segment whose every stem failed stays open, so the next run retries it: the cause
        // may pass, as a file another process held open on Windows.
        if skipped_count > 0 && skipped_count == segment.stems.len() {
            continue;
        }
        segment.state = SegmentState::Recovered;
        segment.repair = Some(SegmentRepair {
            repaired_at,
            is_rebuilt_from_files: false,
        });
        repaired_numbers.push(segment.number);
    }
    repaired_numbers
}

/// Lists each segment that has files on disk but no entry in `audio.json`, and returns the
/// numbers of the segments it recovered.
fn recover_unlisted_segments(
    folder: &Path,
    manifest: &mut AudioManifest,
    files: &BTreeMap<u32, Vec<(Stem, String)>>,
    repaired_at: Timestamp,
) -> Vec<u32> {
    let mut repaired_numbers = Vec::new();
    // Files of a segment `audio.json` never listed, or of a folder that lost its `audio.json`.
    // The other segments, when any, say whose call it is.
    let call_id = manifest
        .segments
        .iter()
        .rev()
        .find_map(|segment| segment.call_id.clone());
    let platform = manifest
        .segments
        .last()
        .map_or(Platform::Other, |segment| segment.platform);
    for (&number, stem_files) in files {
        if manifest
            .segments
            .iter()
            .any(|segment| segment.number == number)
        {
            continue;
        }
        let mut stems = Vec::new();
        let mut is_any_repaired = false;
        for (stem, file) in stem_files {
            let mut record = unlisted_stem(*stem, file.clone());
            is_any_repaired |= repair_or_skip(folder, number, &mut record, false);
            stems.push(record);
        }
        // With every file skipped the segment stays unlisted, so the next run retries it.
        if !is_any_repaired {
            continue;
        }
        manifest.segments.push(SegmentRecord {
            number,
            call_id: call_id.clone(),
            platform,
            state: SegmentState::Recovered,
            clock: None,
            closing_clock: None,
            closed_at: None,
            stems,
            repair: Some(SegmentRepair {
                repaired_at,
                is_rebuilt_from_files: true,
            }),
        });
        repaired_numbers.push(number);
    }
    repaired_numbers
}

/// A stem whose file is on disk but not in the manifest: nothing is known but its name.
fn unlisted_stem(stem: Stem, file: String) -> StemRecord {
    StemRecord {
        stem,
        file,
        first_host_time_ns: None,
        started_at: None,
        last_host_time_ns: None,
        sample_rate_hz: OUTPUT_RATE_HZ,
        samples_written: 0,
        devices: Vec::new(),
        rates_in: Vec::new(),
        gaps: Vec::new(),
        runs_ahead: Vec::new(),
        ring_losses: StemLosses::default(),
        stopped_by: None,
        repair: None,
        cut: None,
    }
}

/// The folder's stem files by segment number: every `NNN-mic.wav` and `NNN-remote.wav`.
fn stem_files(folder: &Path) -> Result<BTreeMap<u32, Vec<(Stem, String)>>, StemWriterError> {
    let mut files: BTreeMap<u32, Vec<(Stem, String)>> = BTreeMap::new();
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(number) = lifefs_core::stem_segment_of(name) else {
            continue;
        };
        for stem in Stem::ALL {
            if name == stem_file_name(number, stem) {
                files
                    .entry(number)
                    .or_default()
                    .push((stem, name.to_owned()));
            }
        }
    }
    for stems in files.values_mut() {
        stems.sort_by_key(|(stem, _)| Stem::ALL.iter().position(|known| known == stem));
    }
    Ok(files)
}
