//! The notes a meeting shows now: the newest complete extraction of its current transcript, or
//! else what its newest run left.

use jiff::Timestamp;
use lifefs_core::MeetingId;
use lifefs_store::Store;

use crate::stored::latest_complete_of_current_transcript;
use crate::{CheckedNotes, Extraction, FailureCode, StoredExtractionError, StoredOutcome, latest};

/// A meeting's notes as its pane shows them. `made_at` is when the run was recorded.
#[derive(Debug, Clone)]
pub enum StandingNotes {
    /// No extraction run yet.
    None,
    /// Complete, made from a transcript equal to the current one: citations index it.
    Current {
        made_at: Timestamp,
        extraction: Extraction,
    },
    /// Complete, made from an older transcript: its citations index another transcript.
    Outdated {
        made_at: Timestamp,
        notes: CheckedNotes,
    },
    Empty {
        made_at: Timestamp,
    },
    Partial {
        made_at: Timestamp,
        failure: FailureCode,
    },
}

/// The notes `meeting` shows now. Transcripts compare by their sha256, never by input revision:
/// a reused extraction keeps the revision it was made on.
///
/// # Errors
/// Returns [`StoredExtractionError::Shape`] when a stored run no longer parses, and
/// [`StoredExtractionError::Store`] when a read fails.
pub async fn standing_notes(
    store: &Store,
    meeting: MeetingId,
) -> Result<StandingNotes, StoredExtractionError> {
    if let Some(stored) = latest_complete_of_current_transcript(store, meeting).await?
        && let StoredOutcome::Complete(extraction) = stored.outcome
    {
        return Ok(StandingNotes::Current {
            made_at: stored.recorded_at,
            extraction,
        });
    }
    let Some(stored) = latest(store, meeting).await? else {
        return Ok(StandingNotes::None);
    };
    let made_at = stored.recorded_at;
    Ok(match stored.outcome {
        StoredOutcome::Complete(extraction) => StandingNotes::Outdated {
            made_at,
            notes: extraction.notes,
        },
        StoredOutcome::Partial { failure } => StandingNotes::Partial { made_at, failure },
        StoredOutcome::Empty => StandingNotes::Empty { made_at },
    })
}
