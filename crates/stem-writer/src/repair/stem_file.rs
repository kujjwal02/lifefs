//! Repair of one stem file: its header, its length and the positions its record lists.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use crate::manifest::{StemFix, StemRecord, StemRepair};
use crate::wav::{BYTES_PER_SAMPLE, HEADER_BYTES, data_bytes, wav_header};
use crate::{OUTPUT_RATE_HZ, StemWriterError};

/// Repairs one stem file and says whether it did. A failure leaves the record's counts as they
/// were and lists the stem as skipped, with the reason and any fix already made to the file.
pub(super) fn repair_or_skip(
    folder: &Path,
    number: u32,
    record: &mut StemRecord,
    is_listed: bool,
) -> bool {
    let mut fixes = Vec::new();
    if !is_listed {
        fixes.push(StemFix::AddedToManifest);
    }
    let Err(error) = repair_stem(folder, number, record, is_listed, &mut fixes) else {
        return true;
    };
    fixes.push(StemFix::Skipped);
    record.repair = Some(StemRepair {
        header_samples_before: None,
        listed_samples_before: is_listed.then_some(record.samples_written),
        trailing_bytes_cut: 0,
        positions_dropped: 0,
        fixes,
        skipped_reason: Some(error.to_string()),
    });
    tracing::warn!(
        file.path = %folder.join(&record.file).display(),
        segment.number = number,
        capture.stem = %record.stem,
        exception.message = %error,
        "stem.repair_skipped"
    );
    false
}

/// Rebuilds one stem file's header from its length and updates its record to match. Writes only
/// the header and the file length; the samples stay as they are.
fn repair_stem(
    folder: &Path,
    number: u32,
    record: &mut StemRecord,
    is_listed: bool,
    fixes: &mut Vec<StemFix>,
) -> Result<(), StemWriterError> {
    let path = folder.join(&record.file);
    let io_error = |source| StemWriterError::Io {
        path: path.clone(),
        source,
    };
    let listed_samples_before = is_listed.then_some(record.samples_written);
    let mut file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            list_missing_file(folder, number, record, listed_samples_before, fixes);
            return Ok(());
        }
        Err(source) => return Err(io_error(source)),
    };
    let file_bytes = file.metadata().map_err(io_error)?.len();
    let (header_samples_before, data_bytes_after, trailing_bytes_cut) =
        rebuild_header(&mut file, &path, file_bytes, fixes)?;
    file.sync_all().map_err(io_error)?;

    let samples_after = u64::from(data_bytes_after) / u64::from(BYTES_PER_SAMPLE);
    record.last_host_time_ns = last_host_time(record, samples_after);
    record.samples_written = samples_after;
    let positions_dropped = cap_positions(record, samples_after, fixes);
    record.repair = Some(StemRepair {
        header_samples_before,
        listed_samples_before,
        trailing_bytes_cut,
        positions_dropped,
        fixes: std::mem::take(fixes),
        skipped_reason: None,
    });
    log_stem_repair(folder, number, record);
    Ok(())
}

/// Lists a stem whose file is gone: its record now counts no samples.
fn list_missing_file(
    folder: &Path,
    number: u32,
    record: &mut StemRecord,
    listed_samples_before: Option<u64>,
    fixes: &mut Vec<StemFix>,
) {
    fixes.push(StemFix::FileMissing);
    record.samples_written = 0;
    record.last_host_time_ns = record.first_host_time_ns;
    let positions_dropped = cap_positions(record, 0, fixes);
    record.repair = Some(StemRepair {
        header_samples_before: None,
        listed_samples_before,
        trailing_bytes_cut: 0,
        positions_dropped,
        fixes: std::mem::take(fixes),
        skipped_reason: None,
    });
    log_stem_repair(folder, number, record);
}

/// Makes the header count every whole sample in the file and cuts a partial last sample.
/// Returns the samples the header counted before, the data bytes it counts now and the bytes cut.
fn rebuild_header(
    file: &mut File,
    path: &Path,
    file_bytes: u64,
    fixes: &mut Vec<StemFix>,
) -> Result<(Option<u64>, u32, u64), StemWriterError> {
    let io_error = |source| StemWriterError::Io {
        path: path.to_owned(),
        source,
    };
    let header_bytes = u64::from(HEADER_BYTES);
    if file_bytes < header_bytes {
        // The writer's buffer never reached the file, so not even the header is whole. One write
        // of the whole header sizes the file.
        write_header(file, 0).map_err(io_error)?;
        fixes.push(StemFix::HeaderWritten);
        return Ok((None, 0, 0));
    }
    let mut header = [0_u8; HEADER_BYTES as usize];
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.read_exact(&mut header))
        .map_err(io_error)?;
    let template = wav_header(0);
    // Every field but the two sizes is fixed for a file this writer made.
    let is_own_layout = header[..4] == template[..4] && header[8..40] == template[8..40];
    if !is_own_layout {
        return Err(StemWriterError::NotOwnWav {
            path: path.to_owned(),
        });
    }
    let counted_bytes = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let file_data_bytes = file_bytes - header_bytes;
    let trailing = file_data_bytes % u64::from(BYTES_PER_SAMPLE);
    let whole_data_bytes = file_data_bytes - trailing;
    let samples = whole_data_bytes / u64::from(BYTES_PER_SAMPLE);
    // Every check comes before the first write, so a skipped file is untouched.
    let data_after = data_bytes(samples).ok_or_else(|| StemWriterError::WavFull {
        path: path.to_owned(),
    })?;
    // The header first: it counts whole samples only, so a file whose cut then fails still
    // plays to the same end.
    if header != wav_header(data_after) {
        write_header(file, data_after).map_err(io_error)?;
        fixes.push(StemFix::HeaderSizesRewritten);
    }
    if trailing > 0 {
        file.set_len(header_bytes + whole_data_bytes)
            .map_err(io_error)?;
        fixes.push(StemFix::PartialSampleCut);
    }
    Ok((
        Some(u64::from(counted_bytes) / u64::from(BYTES_PER_SAMPLE)),
        data_after,
        trailing,
    ))
}

/// Caps the record's file positions at the repaired end, for a file shorter than what the
/// writer recorded, as after a power cut. Entries that start past the end are dropped and
/// counted; ones that run past it end there. The first device and rate start the file, so they
/// stay.
fn cap_positions(record: &mut StemRecord, samples: u64, fixes: &mut Vec<StemFix>) -> u64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "sample counts stay far below 2^52"
    )]
    let end_ms = samples as f64 * 1e3 / f64::from(OUTPUT_RATE_HZ);
    let before =
        record.gaps.len() + record.runs_ahead.len() + record.devices.len() + record.rates_in.len();
    let mut is_trimmed = false;
    record.gaps.retain(|gap| gap.start_ms < end_ms);
    for gap in &mut record.gaps {
        if gap.start_ms + gap.length_ms > end_ms {
            gap.length_ms = end_ms - gap.start_ms;
            is_trimmed = true;
        }
    }
    record.runs_ahead.retain(|span| span.start_ms < end_ms);
    for span in &mut record.runs_ahead {
        if let Some(span_end_ms) = span.end_ms
            && span_end_ms > end_ms
        {
            // The lead shrinks linearly over the span, as `host_time_at` reads it.
            let progress = (end_ms - span.start_ms) / (span_end_ms - span.start_ms).max(1e-9);
            span.end_ahead_ms =
                span.start_ahead_ms + (span.end_ahead_ms - span.start_ahead_ms) * progress;
            span.end_ms = Some(end_ms);
            is_trimmed = true;
        }
    }
    let mut index = 0;
    record.devices.retain(|device| {
        index += 1;
        index == 1 || device.start_ms < end_ms
    });
    let mut index = 0;
    record.rates_in.retain(|rate| {
        index += 1;
        index == 1 || rate.start_ms < end_ms
    });
    let after =
        record.gaps.len() + record.runs_ahead.len() + record.devices.len() + record.rates_in.len();
    let dropped = (before - after) as u64;
    if dropped > 0 || is_trimmed {
        fixes.push(StemFix::PositionsCapped);
    }
    dropped
}

/// Host time at the end of the repaired file. The writer's last value carries its drift
/// estimate, so the samples past it extend it; with no last value, the file position maps
/// through the runs ahead.
fn last_host_time(record: &StemRecord, samples_after: u64) -> Option<u64> {
    let listed_end_ns = record.last_host_time_ns.map(|last_ns| {
        let extra_samples = i128::from(samples_after) - i128::from(record.samples_written);
        let extra_ns = extra_samples * 1_000_000_000 / i128::from(OUTPUT_RATE_HZ);
        u64::try_from(i128::from(last_ns) + extra_ns).unwrap_or(last_ns)
    });
    listed_end_ns.or_else(|| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "sample counts stay far below 2^52"
        )]
        let end_ms = samples_after as f64 * 1e3 / f64::from(OUTPUT_RATE_HZ);
        record.host_time_at(end_ms)
    })
}

fn write_header(file: &mut File, data_bytes: u32) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&wav_header(data_bytes))
}

fn log_stem_repair(folder: &Path, number: u32, record: &StemRecord) {
    let Some(repair) = &record.repair else {
        return;
    };
    tracing::info!(
        file.path = %folder.join(&record.file).display(),
        segment.number = number,
        capture.stem = %record.stem,
        repair.header_samples_before = repair.header_samples_before,
        repair.listed_samples_before = repair.listed_samples_before,
        repair.samples_after = record.samples_written,
        repair.trailing_bytes_cut = repair.trailing_bytes_cut,
        repair.positions_dropped = repair.positions_dropped,
        repair.fixes = %FixList(&repair.fixes),
        "stem.repaired"
    );
}

/// Fixes as one comma-separated log field.
struct FixList<'a>(&'a [StemFix]);

impl std::fmt::Display for FixList<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, fix) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str(",")?;
            }
            write!(formatter, "{fix}")?;
        }
        Ok(())
    }
}
