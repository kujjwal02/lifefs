//! The notes a meeting shows now: the newest complete extraction of its current transcript, else
//! the newest run of that transcript, else the newest notes of an older transcript.

use jiff::Timestamp;
use lifefs_core::MeetingId;
use lifefs_store::{Store, TranscriptVerdict};

use crate::stored::{
    latest_complete_of_current_transcript, latest_of_current_transcript, newest_complete,
};
use crate::{
    CheckedNotes, Extraction, FailureCode, PromptVersion, StoredExtractionError, StoredOutcome,
};

/// A meeting's notes as its pane shows them. `made_at` is when the run was recorded.
#[derive(Debug, Clone)]
pub enum StandingNotes {
    /// No run read the current transcript and no run left notes. A run is due once the
    /// transcript is kept and a model is set.
    None,
    /// The current transcript is too short for a note, and no run left notes: no run will come.
    CallTooShort,
    /// Complete, made from a transcript equal to the current one: citations index it.
    Current {
        made_at: Timestamp,
        extraction: Extraction,
    },
    /// Complete, made from an older transcript, or by a prompt whose line numbering this build
    /// does not know: its citations would name the wrong lines. A failed or empty run on an
    /// older transcript says nothing of the current one, so the older notes stand here too.
    Outdated {
        made_at: Timestamp,
        notes: CheckedNotes,
    },
    /// The newest run on the current transcript found no spoken line.
    Empty { made_at: Timestamp },
    /// The newest run on the current transcript gave no notes.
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
        let made_at = stored.recorded_at;
        return Ok(match PromptVersion::parse(&stored.prompt_version) {
            // `CheckedCitation::transcript_seq` undoes this prompt's numbering from 1.
            Some(PromptVersion::Notes1) => StandingNotes::Current {
                made_at,
                extraction,
            },
            None => StandingNotes::Outdated {
                made_at,
                notes: extraction.notes,
            },
        });
    }
    if let Some(stored) = latest_of_current_transcript(store, meeting).await? {
        let made_at = stored.recorded_at;
        match stored.outcome {
            StoredOutcome::Partial { failure } => {
                return Ok(StandingNotes::Partial { made_at, failure });
            }
            StoredOutcome::Empty => return Ok(StandingNotes::Empty { made_at }),
            // The first read found none, so a complete run read another transcript since.
            StoredOutcome::Complete(_) => {}
        }
    }
    if let Some(stored) = newest_complete(store, meeting).await?
        && let StoredOutcome::Complete(extraction) = stored.outcome
    {
        return Ok(StandingNotes::Outdated {
            made_at: stored.recorded_at,
            notes: extraction.notes,
        });
    }
    Ok(match store.current_transcript_verdict(meeting).await? {
        Some(TranscriptVerdict::TooShort) => StandingNotes::CallTooShort,
        Some(TranscriptVerdict::Kept) | None => StandingNotes::None,
    })
}
