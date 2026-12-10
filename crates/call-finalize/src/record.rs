//! `finalize.json`: what the last finalize of a call folder read and how it ended. The launch
//! run compares it with the manifests now, so a folder is finalized again only when a manifest
//! changed, and a folder that failed or hung is not retried at every launch.

use std::io::Write as _;
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::outcome::{FinalizeOutcome, WrittenVideoPart};
use crate::{FinalizeError, InputTrack, OUTPUT_FILE_NAME, SkipReason, SkippedInput};

pub const FINALIZE_RECORD_FILE_NAME: &str = "finalize.json";

/// Raised when the layout changes in a way an older reader would misread. A reader that meets
/// another version finalizes the folder again and writes its own.
const RECORD_SCHEMA_VERSION: u32 = 2;

/// A run that failed or never finished, killed by the app's time limit or a quit, gets one more
/// try on the same manifests, at the next launch.
const MAX_ATTEMPTS: u32 = 2;

/// The manifests a run planned from, as the file system reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InputStamp {
    audio_manifest: Option<FileStamp>,
    video_manifest: Option<FileStamp>,
}

/// A file's length and last change, as the file system reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileStamp {
    modified_at: Timestamp,
    bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct FinalizeRecord {
    schema_version: u32,
    inputs: InputStamp,
    /// Runs on these same inputs, this one included.
    attempt_count: u32,
    run: RecordedRun,
    recorded_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum RecordedRun {
    /// Planning or writing. Still there after the run means it was killed.
    Started,
    Written {
        skipped_video: Vec<SkippedVideo>,
        /// `call.mp4`'s length when the run wrote it. Records from before it was kept have none.
        #[serde(default)]
        call_file_bytes: Option<u64>,
        /// The frames the mux appended from each placed video part. Records from before it was
        /// kept have none, so no fragment of theirs counts as held by `call.mp4`.
        #[serde(default)]
        written_video: Vec<WrittenVideoPart>,
    },
    NoMedia {
        skipped_video: Vec<SkippedVideo>,
    },
    Failed {
        message: String,
    },
}

/// A video segment, or a part of one, that the run left out of `call.mp4`, and why. Its
/// folder is the only copy of those frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SkippedVideo {
    pub(crate) segment: u32,
    pub(crate) reason: SkipReason,
}

impl InputStamp {
    pub(crate) fn read(folder: &Path) -> Result<Self, FinalizeError> {
        Ok(Self {
            audio_manifest: file_stamp(&folder.join(stem_writer::MANIFEST_FILE_NAME))?,
            video_manifest: file_stamp(&folder.join(video_capture::MANIFEST_FILE_NAME))?,
        })
    }
}

pub(crate) fn file_stamp(path: &Path) -> Result<Option<FileStamp>, FinalizeError> {
    let io_error = |source| FinalizeError::Io {
        path: path.to_owned(),
        source,
    };
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(source)),
    };
    let modified = metadata.modified().map_err(io_error)?;
    let modified_at =
        Timestamp::try_from(modified).map_err(|error| io_error(std::io::Error::other(error)))?;
    Ok(Some(FileStamp {
        modified_at,
        bytes: metadata.len(),
    }))
}

/// Where the folder's finalize stands against its manifests now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FinalizeStanding {
    /// `call.mp4` is written from the current manifests and is still there.
    Written,
    /// The current manifests hold no video and no stem to place.
    NoMedia,
    /// A run is due: none yet, a manifest changed since, `call.mp4` is gone, or a failed or
    /// killed run has a retry left.
    Pending,
    /// Runs on the current manifests failed or were killed with no retry left, or there is no
    /// manifest to finalize from.
    Failed,
}

pub(crate) fn finalize_standing(folder: &Path) -> FinalizeStanding {
    if !has_manifest(folder) {
        return FinalizeStanding::Failed;
    }
    let Ok(inputs) = InputStamp::read(folder) else {
        return FinalizeStanding::Pending;
    };
    let Some(record) = read_record(folder) else {
        return FinalizeStanding::Pending;
    };
    if record.inputs != inputs {
        return FinalizeStanding::Pending;
    }
    match record.run {
        RecordedRun::Written { .. } if folder.join(OUTPUT_FILE_NAME).exists() => {
            FinalizeStanding::Written
        }
        RecordedRun::Written { .. } => FinalizeStanding::Pending,
        RecordedRun::NoMedia { .. } => FinalizeStanding::NoMedia,
        RecordedRun::Started | RecordedRun::Failed { .. }
            if record.attempt_count < MAX_ATTEMPTS =>
        {
            FinalizeStanding::Pending
        }
        RecordedRun::Started | RecordedRun::Failed { .. } => FinalizeStanding::Failed,
    }
}

/// The run that wrote `call.mp4`, as its record keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WrittenRun {
    pub(crate) recorded_at: Timestamp,
    /// `None` in a record from before the length was kept.
    pub(crate) call_file_bytes: Option<u64>,
    /// Empty in a record from before the spans were kept.
    pub(crate) written_video: Vec<WrittenVideoPart>,
}

/// The run that wrote `call.mp4` from the manifests as they are now, while `call.mp4` is still
/// there: the folder's `finalize_standing` is `Written`. `None` in any other standing.
pub(crate) fn written_run(folder: &Path) -> Option<WrittenRun> {
    if finalize_standing(folder) != FinalizeStanding::Written {
        return None;
    }
    match read_record(folder)? {
        FinalizeRecord {
            run:
                RecordedRun::Written {
                    call_file_bytes,
                    written_video,
                    ..
                },
            recorded_at,
            ..
        } => Some(WrittenRun {
            recorded_at,
            call_file_bytes,
            written_video,
        }),
        FinalizeRecord {
            run: RecordedRun::Started | RecordedRun::NoMedia { .. } | RecordedRun::Failed { .. },
            ..
        } => None,
    }
}

/// The run that wrote the `call.mp4` a media purge deleted since, from the manifests as they are
/// now. `None` while anything is at `call.mp4`, or when the record is of another run or other
/// manifests: then what `call.mp4` held cannot be told.
pub(crate) fn written_run_of_deleted_call_file(folder: &Path) -> Option<WrittenRun> {
    match std::fs::symlink_metadata(folder.join(OUTPUT_FILE_NAME)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) | Err(_) => return None,
    }
    let record = read_record(folder)?;
    if InputStamp::read(folder).ok()? != record.inputs {
        return None;
    }
    match record.run {
        RecordedRun::Written {
            call_file_bytes,
            written_video,
            ..
        } => Some(WrittenRun {
            recorded_at: record.recorded_at,
            call_file_bytes,
            written_video,
        }),
        RecordedRun::Started | RecordedRun::NoMedia { .. } | RecordedRun::Failed { .. } => None,
    }
}

/// Whether the manifests changed after the run that wrote `call.mp4`, as when a user Stop's cut
/// ran after the mux. A `call.mp4` with no written run that reads, or a manifest whose stamp
/// does not read, counts as changed: what it holds cannot be told.
pub(crate) fn changed_since_written(folder: &Path) -> bool {
    let written =
        read_record(folder).filter(|record| matches!(record.run, RecordedRun::Written { .. }));
    match written {
        Some(record) => InputStamp::read(folder).map_or(true, |inputs| inputs != record.inputs),
        None => folder.join(OUTPUT_FILE_NAME).exists(),
    }
}

/// An audio-only call has `audio.json` alone, and it is finalized too.
fn has_manifest(folder: &Path) -> bool {
    folder.join(stem_writer::MANIFEST_FILE_NAME).exists()
        || folder.join(video_capture::MANIFEST_FILE_NAME).exists()
}

/// Whether the folder has media that `call.mp4` does not hold yet, and no finished or failed
/// run on the same manifests.
#[must_use]
pub fn needs_finalize(folder: &Path) -> bool {
    finalize_standing(folder) == FinalizeStanding::Pending
}

/// Marks the run begun before any media is read, so a run killed in the middle still counts.
pub(crate) fn write_started(folder: &Path, inputs: &InputStamp) -> Result<(), FinalizeError> {
    let attempt_count = read_record(folder)
        .filter(|record| record.inputs == *inputs)
        .map_or(1, |record| record.attempt_count + 1);
    write_record(folder, *inputs, attempt_count, RecordedRun::Started)
}

pub(crate) fn write_finished(
    folder: &Path,
    inputs: &InputStamp,
    outcome: &FinalizeOutcome,
) -> Result<(), FinalizeError> {
    let run = match outcome {
        FinalizeOutcome::NoMedia { skipped } => RecordedRun::NoMedia {
            skipped_video: skipped_video(skipped),
        },
        FinalizeOutcome::Written(summary) => RecordedRun::Written {
            skipped_video: skipped_video(&summary.skipped),
            call_file_bytes: Some(
                std::fs::metadata(&summary.file)
                    .map_err(|source| FinalizeError::Io {
                        path: summary.file.clone(),
                        source,
                    })?
                    .len(),
            ),
            written_video: summary.written_video.clone(),
        },
        FinalizeOutcome::Failed { message } => RecordedRun::Failed {
            message: message.clone(),
        },
    };
    // A run that failed before it marked itself started is an attempt of its own.
    let attempt_count = match read_record(folder).filter(|record| record.inputs == *inputs) {
        Some(record) if matches!(record.run, RecordedRun::Started) => record.attempt_count,
        Some(record) => record.attempt_count + 1,
        None => 1,
    };
    write_record(folder, *inputs, attempt_count, run)
}

fn skipped_video(skipped: &[SkippedInput]) -> Vec<SkippedVideo> {
    skipped
        .iter()
        .filter(|input| input.track == InputTrack::Video)
        .map(|input| SkippedVideo {
            segment: input.segment,
            reason: input.reason,
        })
        .collect()
}

fn read_record(folder: &Path) -> Option<FinalizeRecord> {
    let text = std::fs::read_to_string(folder.join(FINALIZE_RECORD_FILE_NAME)).ok()?;
    serde_json::from_str::<FinalizeRecord>(&text)
        .ok()
        .filter(|record| record.schema_version == RECORD_SCHEMA_VERSION)
}

/// Written beside, then renamed, so a reader never sees half a record.
fn write_record(
    folder: &Path,
    inputs: InputStamp,
    attempt_count: u32,
    run: RecordedRun,
) -> Result<(), FinalizeError> {
    let record = FinalizeRecord {
        schema_version: RECORD_SCHEMA_VERSION,
        inputs,
        attempt_count,
        run,
        recorded_at: Timestamp::now(),
    };
    write_json_atomically(folder, FINALIZE_RECORD_FILE_NAME, &record)
}

/// Writes `record` as `file_name` in `folder`: beside it first, synced, then renamed into place.
pub(crate) fn write_json_atomically(
    folder: &Path,
    file_name: &str,
    record: &impl Serialize,
) -> Result<(), FinalizeError> {
    let path = folder.join(file_name);
    let text = serde_json::to_string_pretty(record).map_err(|source| FinalizeError::Record {
        path: path.clone(),
        source,
    })?;
    let partial = folder.join(format!(".{file_name}.partial"));
    let io_error = |source| FinalizeError::Io {
        path: path.clone(),
        source,
    };
    let mut file = std::fs::File::create(&partial).map_err(io_error)?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(io_error)?;
    std::fs::rename(&partial, &path).map_err(io_error)
}
