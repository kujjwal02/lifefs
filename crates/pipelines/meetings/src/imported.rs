//! What a meeting `lifefs import mc` brought in gives its note (decision 99): a render of a
//! transcript read from an mc note writes mc's row id and how mc transcribed it, as mc's note
//! did. No deploy reruns imported history: a step that lacks what only the importer stores waits
//! for the owner.

use lifefs_core::{InputRevision, MeetingId, TranscriptionSource};
use lifefs_store::{ImportedNoteSource, InputOrigin, Store};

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
        }) => Ok((Some(legacy_id.as_i64()), transcription)),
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
/// the owner when only the importer could store it, since no deploy can make one; a meeting
/// lifefs captured hit a bug upstream.
pub(crate) async fn missing_input(store: &Store, meeting: MeetingId, what: String) -> StepFault {
    match store.input_origin(meeting).await {
        Ok(InputOrigin::McHistory) => StepFault::needs_user(format!("{what}: {IMPORT_HINT}")),
        Ok(InputOrigin::Captured) => StepFault::needs_code_fix(what),
        Err(error) => StepFault::store(&error),
    }
}
