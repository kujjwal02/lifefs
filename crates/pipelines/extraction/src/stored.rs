//! Extraction runs in the store: one append-only row per run, with the prompt version.

use jiff::Timestamp;
use lifefs_core::{InputRevision, MeetingId, TranscriptSha256};
use lifefs_store::{ExtractionBody, NewExtraction, Store};

use crate::{Extraction, ExtractionOutcome, ExtractionRun, FailureCode};

/// A stored extraction run, read back.
#[derive(Debug, Clone)]
pub struct StoredExtraction {
    pub id: i64,
    pub input_revision: InputRevision,
    pub prompt_version: String,
    pub runner: String,
    pub model: String,
    pub repair_turns: u8,
    pub recorded_at: Timestamp,
    pub outcome: StoredOutcome,
}

#[derive(Debug, Clone)]
pub enum StoredOutcome {
    Complete(Extraction),
    Partial { failure: FailureCode },
    Empty,
}

#[derive(Debug, thiserror::Error)]
pub enum StoredExtractionError {
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    /// The stored notes do not match this crate's `Extraction`, or the failure code is not a
    /// [`FailureCode`]: the schema changed.
    #[error("stored extraction {id} does not match the extraction shape")]
    Shape { id: i64 },
}

/// The transcript an extraction run read: its input revision and the SHA-256 of its stored
/// JSON. A rerun can replace a revision's transcript, so the hash names the one the citations
/// index.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptRead {
    pub input_revision: InputRevision,
    pub transcript_sha256: TranscriptSha256,
}

/// Records `run` for `meeting`, made from the transcript `read`. Returns the row id.
///
/// # Errors
/// Returns [`StoredExtractionError::Store`] when the meeting does not exist or the write fails.
pub async fn save(
    store: &Store,
    meeting: MeetingId,
    read: TranscriptRead,
    run: &ExtractionRun,
) -> Result<i64, StoredExtractionError> {
    let body = match &run.outcome {
        ExtractionOutcome::Complete(extraction) => ExtractionBody::Complete(
            serde_json::to_value(extraction).map_err(lifefs_store::Error::Json)?,
        ),
        ExtractionOutcome::Partial(failure) => ExtractionBody::Partial {
            failure_code: failure.code().to_owned(),
        },
        ExtractionOutcome::Empty => ExtractionBody::Empty,
    };
    let new = NewExtraction {
        meeting_id: meeting,
        input_revision: read.input_revision,
        transcript_sha256: read.transcript_sha256,
        prompt_version: run.prompt_version.to_owned(),
        runner: run.runner.as_str().to_owned(),
        model: run.model.clone(),
        repair_turns: run.repair_turns,
        body,
    };
    Ok(store.add_extraction(&new).await?)
}

/// The newest extraction run of `meeting`, or `None` when it has none.
///
/// # Errors
/// Returns [`StoredExtractionError::Shape`] when the stored notes no longer parse, and
/// [`StoredExtractionError::Store`] when the read fails.
pub async fn latest(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .latest_extraction(meeting)
        .await?
        .map(stored_extraction)
        .transpose()
}

/// The newest complete extraction of `meeting` that read a transcript equal to its current one,
/// on any input revision. A failed or empty run after it does not hide it.
///
/// # Errors
/// As [`latest`].
pub(crate) async fn latest_complete_of_current_transcript(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .current_transcript_complete_extraction(meeting)
        .await?
        .map(stored_extraction)
        .transpose()
}

/// The newest run of any status of `meeting` that read a transcript equal to its current one.
///
/// # Errors
/// As [`latest`].
pub(crate) async fn latest_of_current_transcript(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .current_transcript_latest_extraction(meeting)
        .await?
        .map(stored_extraction)
        .transpose()
}

/// The newest complete extraction of `meeting`, whatever transcript it read.
///
/// # Errors
/// As [`latest`].
pub(crate) async fn newest_complete(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .newest_complete_extraction(meeting)
        .await?
        .map(stored_extraction)
        .transpose()
}

/// The newest complete extraction of `meeting` that read a transcript with `transcript_sha256`.
/// A failed or empty run after it does not hide it.
///
/// # Errors
/// As [`latest`].
pub async fn latest_complete(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &TranscriptSha256,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .latest_complete_extraction(meeting, transcript_sha256)
        .await?
        .map(stored_extraction)
        .transpose()
}

/// The newest complete extraction of `meeting` recorded before runs kept their transcript's
/// hash, whose revision's transcript now has `transcript_sha256`. A render keeps its notes until
/// a run on `transcript_sha256` replaces them.
///
/// # Errors
/// As [`latest`].
pub async fn unhashed_complete(
    store: &Store,
    meeting: MeetingId,
    transcript_sha256: &TranscriptSha256,
) -> Result<Option<StoredExtraction>, StoredExtractionError> {
    store
        .unhashed_complete_extraction(meeting, transcript_sha256)
        .await?
        .map(stored_extraction)
        .transpose()
}

fn stored_extraction(
    record: lifefs_store::ExtractionRecord,
) -> Result<StoredExtraction, StoredExtractionError> {
    let outcome = match record.body {
        ExtractionBody::Complete(document) => StoredOutcome::Complete(
            serde_json::from_value(document)
                .map_err(|_| StoredExtractionError::Shape { id: record.id })?,
        ),
        ExtractionBody::Partial { failure_code } => StoredOutcome::Partial {
            failure: failure_code
                .parse()
                .map_err(|_| StoredExtractionError::Shape { id: record.id })?,
        },
        ExtractionBody::Empty => StoredOutcome::Empty,
    };
    Ok(StoredExtraction {
        id: record.id,
        input_revision: record.input_revision,
        prompt_version: record.prompt_version,
        runner: record.runner,
        model: record.model,
        repair_turns: record.repair_turns,
        recorded_at: record.recorded_at,
        outcome,
    })
}
