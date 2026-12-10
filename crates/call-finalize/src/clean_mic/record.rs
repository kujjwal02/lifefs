//! `mic-clean.json`: the stems each clean mic stem was made from. A clean stem is used only while
//! its stems are as they were then, so a Stop's cut or a restore makes it due again.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::FinalizeError;
use crate::record::{FileStamp, write_json_atomically};

pub(crate) const CLEAN_MIC_RECORD_FILE_NAME: &str = "mic-clean.json";

/// Raised when the layout changes in a way an older reader would misread.
const RECORD_SCHEMA_VERSION: u32 = 1;

/// Raised when the cleaner's settings or loop change, so every clean stem is made again.
const CLEANER_VERSION: u32 = 1;

/// What one segment's clean mic stem is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SegmentInputs {
    pub(crate) segment: u32,
    pub(crate) mic: FileStamp,
    pub(crate) reference: Reference,
}

/// The far end the echo canceller hears: what the speakers played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Reference {
    /// The segment has no remote stem with a stamped sample. The cleaner hears silence, so it
    /// suppresses noise alone.
    Silent,
    /// The remote stem. Its first sample comes `lead_samples` after the mic's first sample on
    /// the host clock; a negative lead means before.
    RemoteStem { stamp: FileStamp, lead_samples: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct CleanedSegment {
    inputs: SegmentInputs,
    cleaner_version: u32,
    clean: FileStamp,
}

#[derive(Debug, Serialize, Deserialize)]
struct CleanMicRecord {
    schema_version: u32,
    segments: Vec<CleanedSegment>,
}

/// Where one segment's clean mic stem stands against its stems now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CleanStanding {
    /// Made by this cleaner from the stems as they are now, and unchanged since.
    Fresh,
    /// None yet, a stem changed since, the clean file changed or is gone, or an older cleaner
    /// made it.
    Due,
}

/// The folder's record. A missing record, or one from another schema, holds no segment.
pub(crate) struct CleanedSegments {
    segments: Vec<CleanedSegment>,
}

impl CleanedSegments {
    pub(crate) fn read(folder: &Path) -> Result<Self, FinalizeError> {
        let path = folder.join(CLEAN_MIC_RECORD_FILE_NAME);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    segments: Vec::new(),
                });
            }
            Err(source) => return Err(FinalizeError::Io { path, source }),
        };
        // Every clean stem a record no longer vouches for is due, and is made again.
        let segments = match serde_json::from_str::<CleanMicRecord>(&text) {
            Ok(record) if record.schema_version == RECORD_SCHEMA_VERSION => record.segments,
            Ok(_) => Vec::new(),
            Err(_) => {
                log_unreadable_record();
                Vec::new()
            }
        };
        Ok(Self { segments })
    }

    /// Where the clean stem of `inputs.segment` stands. `clean` is the clean file's stamp now.
    pub(crate) fn standing(
        &self,
        inputs: &SegmentInputs,
        clean: Option<FileStamp>,
    ) -> CleanStanding {
        let recorded = self
            .segments
            .iter()
            .find(|cleaned| cleaned.inputs.segment == inputs.segment);
        standing(recorded, inputs, clean)
    }

    /// Records the clean stem of `inputs.segment`, in place of any earlier one, and stores the
    /// record.
    pub(crate) fn record_cleaned(
        &mut self,
        folder: &Path,
        inputs: SegmentInputs,
        clean: FileStamp,
    ) -> Result<(), FinalizeError> {
        self.segments
            .retain(|cleaned| cleaned.inputs.segment != inputs.segment);
        self.segments.push(CleanedSegment {
            inputs,
            cleaner_version: CLEANER_VERSION,
            clean,
        });
        self.segments.sort_by_key(|cleaned| cleaned.inputs.segment);
        let record = CleanMicRecord {
            schema_version: RECORD_SCHEMA_VERSION,
            segments: self.segments.clone(),
        };
        write_json_atomically(folder, CLEAN_MIC_RECORD_FILE_NAME, &record)
    }
}

fn log_unreadable_record() {
    tracing::warn!(
        error.kind = "clean_mic.record_unreadable",
        "mic-clean.json does not read; every clean mic stem is made again"
    );
}

/// Fresh only when the record names these exact inputs, this cleaner made the file, and the
/// file is the one it wrote.
fn standing(
    recorded: Option<&CleanedSegment>,
    inputs: &SegmentInputs,
    clean: Option<FileStamp>,
) -> CleanStanding {
    match recorded {
        Some(cleaned)
            if cleaned.inputs == *inputs
                && cleaned.cleaner_version == CLEANER_VERSION
                && Some(cleaned.clean) == clean =>
        {
            CleanStanding::Fresh
        }
        Some(_) | None => CleanStanding::Due,
    }
}
