//! The clean mic stem: each closed segment's mic stem with the far end's echo cancelled and the
//! background noise suppressed, written beside it as `NNN-mic.clean.wav`. On built-in speakers
//! the mic hears the remote voice about 60 ms late, so a mix of the raw stems plays it twice and
//! speech-to-text hears it as the owner's words.
//!
//! The clean stem is derived: the raw stems stay as they are, and `mic-clean.json` names the
//! stems each clean stem was made from. A reader takes the clean stem only while those stems are
//! unchanged (`stem_file_to_read`), so a Stop's cut or a restore makes it due again and the raw
//! stem is read until it is made again. A segment with no remote stem, or a silent one, still
//! gets the noise suppression.

mod echo;
mod record;

use std::path::{Path, PathBuf};
use std::time::Instant;

use stem_timing::Stem;
use stem_writer::{AudioManifest, HeldFolder, SegmentRecord, SegmentState, StemRecord};

use crate::record::{FileStamp, file_stamp};
use crate::{CallTimeline, FinalizeError};
use echo::RenderInput;
use record::{
    CLEAN_MIC_RECORD_FILE_NAME, CleanStanding, CleanedSegments, Reference, SegmentInputs,
};

/// The end of every clean stem's name: `001-mic.clean.wav`.
const CLEAN_NAME_END: &str = "-mic.clean.wav";

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// Repairs the folder itself, with the held cuts, so it never cleans audio from after a Stop.
/// Then it makes the clean mic stem of each closed or recovered segment whose clean stem is due.
/// A fresh one is left as it is, so a second run does nothing.
///
/// # Errors
///
/// `Recording` while a capture writes the folder, `StemCut` when a held cut did not run, `Io`
/// when a stem or the record cannot be read or written, or `CleanMic` when the canceller fails.
pub fn clean_mic_stems(held: &HeldFolder) -> Result<(), FinalizeError> {
    crate::repair_call_folder(held)?;
    clean_repaired_folder(held.folder())
}

/// `clean_mic_stems` for a caller that repaired the folder under its hold just before.
pub(crate) fn clean_repaired_folder(folder: &Path) -> Result<(), FinalizeError> {
    let Some(audio) = audio_manifest(folder)? else {
        return Ok(());
    };
    let mut cleaned = CleanedSegments::read(folder)?;
    for segment in &audio.segments {
        let Some(cleaning) = SegmentCleaning::of(folder, segment)? else {
            continue;
        };
        let clean = folder.join(clean_file_name(segment.number));
        match cleaned.standing(&cleaning.inputs, file_stamp(&clean)?) {
            CleanStanding::Fresh => continue,
            CleanStanding::Due => {}
        }
        let started = Instant::now();
        let stamp = cleaning.write(folder, &clean)?;
        cleaned.record_cleaned(folder, cleaning.inputs, stamp)?;
        log_cleaned(segment.number, started);
    }
    Ok(())
}

/// The file a reader of `stem` in `segment` reads: the clean mic stem while it is fresh, else
/// the stem's own file.
///
/// # Errors
///
/// `Io` when a stem, the clean stem or the record cannot be looked up.
pub fn stem_file_to_read(
    folder: &Path,
    segment: &SegmentRecord,
    stem: &StemRecord,
) -> Result<PathBuf, FinalizeError> {
    let raw = folder.join(&stem.file);
    match stem.stem {
        Stem::Remote => return Ok(raw),
        Stem::Mic => {}
    }
    let Some(cleaning) = SegmentCleaning::of(folder, segment)? else {
        return Ok(raw);
    };
    let clean = folder.join(clean_file_name(segment.number));
    Ok(
        match CleanedSegments::read(folder)?.standing(&cleaning.inputs, file_stamp(&clean)?) {
            CleanStanding::Fresh => clean,
            CleanStanding::Due => raw,
        },
    )
}

/// Points each placed mic stem of the mix at its clean stem, where that is fresh.
pub(crate) fn mix_clean_mic(
    folder: &Path,
    timeline: &mut CallTimeline,
) -> Result<(), FinalizeError> {
    let Some(audio) = audio_manifest(folder)? else {
        return Ok(());
    };
    for placed in &mut timeline.stems {
        let segment = audio
            .segments
            .iter()
            .find(|segment| segment.number == placed.segment);
        let stem = segment.and_then(|segment| {
            segment
                .stems
                .iter()
                .find(|record| record.stem == placed.stem)
        });
        if let (Some(segment), Some(stem)) = (segment, stem) {
            placed.file = stem_file_to_read(folder, segment, stem)?;
        }
    }
    Ok(())
}

/// Deletes every clean mic stem, its partial file and the record, as the media purge deletes
/// the stems they came from. A file already gone is no error.
///
/// # Errors
///
/// `Io` naming the folder or the first file that could not be removed.
pub fn delete_clean_mic_stems(folder: &Path) -> Result<(), FinalizeError> {
    let io_error = |source| FinalizeError::Io {
        path: folder.to_owned(),
        source,
    };
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error(source)),
    };
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if is_clean_mic_name(&entry.file_name().to_string_lossy()) {
            crate::remove_if_present(&entry.path())?;
        }
    }
    Ok(())
}

/// A clean stem, the record, or the partial file of either.
fn is_clean_mic_name(name: &str) -> bool {
    let name = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".partial"))
        .unwrap_or(name);
    name == CLEAN_MIC_RECORD_FILE_NAME || name.ends_with(CLEAN_NAME_END)
}

fn clean_file_name(segment: u32) -> String {
    format!("{segment:03}{CLEAN_NAME_END}")
}

fn audio_manifest(folder: &Path) -> Result<Option<AudioManifest>, FinalizeError> {
    if folder.join(stem_writer::MANIFEST_FILE_NAME).exists() {
        Ok(Some(AudioManifest::load(folder)?))
    } else {
        Ok(None)
    }
}

/// One segment's mic stem, the far end its echo comes from, and the inputs the record keeps.
struct SegmentCleaning {
    mic: PathBuf,
    render: RenderInput,
    inputs: SegmentInputs,
}

impl SegmentCleaning {
    /// `None` for an open segment, and for a mic stem with no stamped sample or no file: such a
    /// stem has nothing to clean.
    fn of(folder: &Path, segment: &SegmentRecord) -> Result<Option<Self>, FinalizeError> {
        match segment.state {
            SegmentState::Open => return Ok(None),
            SegmentState::Closed | SegmentState::Recovered => {}
        }
        let stamped = |wanted: Stem| {
            segment
                .stems
                .iter()
                .find(|record| record.stem == wanted)
                .and_then(|record| Some((record, record.first_host_time_ns?)))
        };
        let Some((mic_record, mic_first_ns)) = stamped(Stem::Mic) else {
            return Ok(None);
        };
        let mic = folder.join(&mic_record.file);
        let Some(mic_stamp) = file_stamp(&mic)? else {
            return Ok(None);
        };
        let remote = match stamped(Stem::Remote) {
            Some((remote_record, remote_first_ns)) => {
                let file = folder.join(&remote_record.file);
                file_stamp(&file)?.map(|stamp| (file, stamp, remote_first_ns))
            }
            None => None,
        };
        let (render, reference) = match remote {
            Some((file, stamp, remote_first_ns)) => {
                let lead_samples = lead_samples(mic_first_ns, remote_first_ns);
                (
                    RenderInput::RemoteStem { file, lead_samples },
                    Reference::RemoteStem {
                        stamp,
                        lead_samples,
                    },
                )
            }
            None => (RenderInput::Silent, Reference::Silent),
        };
        Ok(Some(Self {
            mic,
            render,
            inputs: SegmentInputs {
                segment: segment.number,
                mic: mic_stamp,
                reference,
            },
        }))
    }

    /// Writes the clean stem beside `clean`, then renames it into place, so a reader never
    /// sees half a file. Returns the stamp of the file in place.
    fn write(&self, folder: &Path, clean: &Path) -> Result<FileStamp, FinalizeError> {
        let name = clean_file_name(self.inputs.segment);
        let partial = folder.join(format!(".{name}.partial"));
        echo::write_clean_mic(&self.mic, &self.render, &partial)?;
        let io_error = |source| FinalizeError::Io {
            path: clean.to_owned(),
            source,
        };
        std::fs::rename(&partial, clean).map_err(io_error)?;
        std::fs::File::open(folder)
            .and_then(|directory| directory.sync_all())
            .map_err(io_error)?;
        file_stamp(clean)?.ok_or_else(|| {
            io_error(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the clean stem is gone after its rename",
            ))
        })
    }
}

/// Samples from the mic's first sample to the remote's on the host clock, to the nearest.
fn lead_samples(mic_first_ns: u64, remote_first_ns: u64) -> i64 {
    let lead_ns = i128::from(remote_first_ns) - i128::from(mic_first_ns);
    let rate = i128::from(stem_writer::OUTPUT_RATE_HZ);
    let half = NANOS_PER_SECOND / 2 * lead_ns.signum();
    i64::try_from((lead_ns * rate + half) / NANOS_PER_SECOND).unwrap_or(0)
}

fn log_cleaned(segment_number: u32, started: Instant) {
    tracing::info!(
        segment.number = segment_number,
        duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "the mic stem of a segment was cleaned"
    );
}
