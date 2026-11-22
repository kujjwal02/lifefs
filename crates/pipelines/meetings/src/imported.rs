//! What a meeting `lifefs import mc` brought in gives its note (decision 99): a render of a
//! transcript read from an mc note writes mc's row id and how mc transcribed it, as mc's note
//! did. No deploy reruns imported history: a step that lacks what only the importer stores waits
//! for the owner.

use lifefs_core::legacy::{LegacySttReason, LegacyTranscription};
use lifefs_core::{InputRevision, MeetingId};
use lifefs_projector::{FallbackReason, TranscriptionSource};
use lifefs_store::{ImportedNoteSource, Store};

use crate::fault::StepFault;

/// The hint a step gives when an imported meeting lacks what only the importer stores.
const IMPORT_HINT: &str = "it was imported from meeting-capture, and only `lifefs import mc` \
     stores its transcript, read from the `## Transcript` section of its note";

/// The legacy meeting id and the transcription the note shows. A transcript the transcribe step
/// made gives no legacy id and `TranscriptionSource::Captions`.
pub(crate) async fn note_source(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<(Option<i64>, TranscriptionSource), StepFault> {
    let source = store
        .imported_note_source(meeting, revision)
        .await
        .map_err(|error| StepFault::store(&error))?;
    match source {
        None => Ok((None, TranscriptionSource::Captions)),
        Some(ImportedNoteSource {
            legacy_id,
            transcription: Some(transcription),
        }) => Ok((
            Some(legacy_id.as_i64()),
            transcription_source(transcription),
        )),
        Some(ImportedNoteSource {
            transcription: None,
            ..
        }) => Err(StepFault::needs_user(
            "lifefs holds no record of how mc transcribed this meeting's transcript. Run \
             `lifefs import mc` again; if its report lists a problem for this meeting's note or \
             counts the note as deleted, restore the note as mc wrote it and import again"
                .to_owned(),
        )),
    }
}

/// A step that needs the meeting's transcript or input found none. An imported meeting waits for
/// the owner, since no deploy can make one; any other meeting hit a bug upstream.
pub(crate) async fn missing_input(store: &Store, meeting: MeetingId, what: String) -> StepFault {
    match store.is_mc_imported(meeting).await {
        Ok(true) => StepFault::needs_user(format!("{what}: {IMPORT_HINT}")),
        Ok(false) => StepFault::needs_code_fix(what),
        Err(error) => StepFault::store(&error),
    }
}

fn transcription_source(transcription: LegacyTranscription) -> TranscriptionSource {
    match transcription {
        LegacyTranscription::Captions => TranscriptionSource::Captions,
        LegacyTranscription::Pending {
            provider_label,
            reason,
        } => TranscriptionSource::Pending {
            provider_label,
            reason: reason.map(fallback_reason),
        },
        LegacyTranscription::CaptionsKept {
            provider_label,
            reason,
            error,
        } => TranscriptionSource::CaptionsKept {
            provider_label,
            reason: reason.map(fallback_reason),
            error,
        },
        LegacyTranscription::Speech {
            provider_label,
            provider,
            reason,
            speech_min,
            has_caption_lines,
        } => TranscriptionSource::Speech {
            provider_label,
            provider,
            reason: fallback_reason(reason),
            speech_min,
            has_caption_lines,
        },
    }
}

const fn fallback_reason(reason: LegacySttReason) -> FallbackReason {
    match reason {
        LegacySttReason::Empty => FallbackReason::Empty,
        LegacySttReason::TooFew => FallbackReason::TooFew,
        LegacySttReason::Failed => FallbackReason::Failed,
        LegacySttReason::Sparse => FallbackReason::Sparse,
        LegacySttReason::OtherLanguage => FallbackReason::OtherLanguage,
        LegacySttReason::NonEnglishSpeech => FallbackReason::NonEnglishSpeech,
        LegacySttReason::Garbled => FallbackReason::Garbled,
        LegacySttReason::Forced => FallbackReason::Forced,
    }
}
