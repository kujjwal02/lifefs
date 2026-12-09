//! `RenderNote`: the projector's plan, the pending hash stored, the lease confirmed, then the
//! write. A note with no standing extraction is written partial (decision 18). The plan replays
//! the editors' stored corrections on the fresh note, and the store records the render as note
//! revisions (decision 76).
//!
//! A whole-note write refuses a note the owner edited inside a section. When the fresh render
//! then changes one section only, such as the recording links after an upload, that section is
//! spliced in and every other section stays as the owner left it. A render that changes no
//! section writes nothing. A render that changes several sections, or meets an edit it cannot
//! place, records the refusal and fails for the owner (decision 141).

use std::collections::BTreeSet;
use std::path::PathBuf;

use lifefs_core::{FailureKind, InputRevision, MeetingId, PipelineVersion};
use lifefs_extraction::StoredOutcome;
use lifefs_projector::{
    EditPolicy, Extraction, LibraryTitle, NoteModel, NoteOwnership, ProjectorError,
    changes_only_section_text,
};
use lifefs_settings::Settings;
use lifefs_store::{
    MeetingTitleSource, NoteStatus, NoteWriteOutcome, RenderedNote, RenderedNoteOutcome, Store,
    StoredCorrection,
};

use crate::extract::note_extraction;
use crate::fault::StepFault;
use crate::note_plan::{NoteWrite, keeping_edits};
use crate::note_record::{WriteTarget, path_text, record_kept, record_refusal, write_planned};
use crate::{LeaseCheck, StepSettings, imported, note_model, note_template, recording, transcribe};

/// What a render wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RenderReport {
    pub status: NoteStatus,
    pub outcome: NoteWriteOutcome,
    pub bytes_written: u64,
}

pub(crate) async fn run<L: LeaseCheck>(
    store: &Store,
    pipeline_version: &PipelineVersion,
    meeting: MeetingId,
    revision: InputRevision,
    step_settings: &StepSettings,
    edit_policy: EditPolicy,
    lease: &L,
) -> Result<RenderReport, StepFault> {
    if !step_settings.notes_folder.is_absolute() {
        return Err(StepFault::needs_user(
            "notes.folder must be an absolute path".to_owned(),
        ));
    }
    let mut model = note(store, meeting, revision, &step_settings.settings).await?;
    let status = match model.extraction {
        Extraction::Complete { .. } => NoteStatus::Complete,
        Extraction::Partial => NoteStatus::Partial,
    };
    let corrections = store
        .note_corrections(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let ownership = ownership(store, meeting, &step_settings.notes_folder).await?;
    let target = WriteTarget {
        store,
        pipeline_version,
        meeting,
        revision,
        status,
    };
    let written = match keeping_edits(
        &mut model,
        &ownership,
        &corrections,
        &step_settings.notes_folder,
        edit_policy,
    )? {
        NoteWrite::Plan(plan) => write_planned(&target, plan, lease).await?,
        NoteWrite::NothingChanged {
            rendered_markdown,
            note_path,
        } => record_kept(&target, &note_path, rendered_markdown).await?,
        NoteWrite::RefusedForEdits(refusal) => {
            return Err(record_refusal(&target, &refusal, lease).await);
        }
    };
    record_revisions(store, meeting, &written.rendered_markdown, &corrections).await?;
    let report = RenderReport {
        status,
        outcome: written.outcome,
        bytes_written: written.bytes_written,
    };
    log_rendered(report);
    Ok(report)
}

async fn note(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
) -> Result<NoteModel, StepFault> {
    let kept = transcribe::kept(store, meeting, revision).await?;
    let calendar = store
        .calendar_match(meeting, revision)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let extraction = match note_extraction(store, meeting, &kept.sha256).await? {
        Some(stored) => match stored.outcome {
            StoredOutcome::Complete(extraction) => Extraction::Complete {
                notes: note_model::extracted_notes(extraction.notes),
                provider_label: format!("{}/{}", stored.runner, stored.model),
            },
            StoredOutcome::Partial { .. } | StoredOutcome::Empty => Extraction::Partial,
        },
        None => Extraction::Partial,
    };
    // Never the host zone: a render on Linux and on the Mac must give the same bytes.
    let time_zone = settings.time_zone_in_effect().zone().clone();
    let library_title = library_title(store, meeting).await?;
    let recording = recording::links(store, meeting, &time_zone).await?;
    let (legacy_meeting_id, transcription) =
        imported::note_source(store, meeting, revision).await?;
    let owner_notes_markdown = store
        .owner_notes(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
        .map(|notes| notes.markdown)
        .unwrap_or_default();
    Ok(NoteModel {
        meeting_id: meeting,
        legacy_meeting_id,
        transcript: kept.transcript,
        calendar_match: note_model::calendar_match(calendar),
        extraction,
        my_name: settings.my_name.clone(),
        time_zone,
        recording,
        transcription,
        library_title,
        owner_notes_markdown,
        template: note_template::owner_or_built_in(),
    })
}

/// The title the library gave the meeting: a generated or the owner's one.
async fn library_title(store: &Store, meeting: MeetingId) -> Result<LibraryTitle, StepFault> {
    let stored_title = store
        .meeting_title(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(match stored_title {
        None => LibraryTitle::FromCapture,
        Some(title) => match title.source {
            // The transcript carries the captured title itself.
            MeetingTitleSource::Captured => LibraryTitle::FromCapture,
            MeetingTitleSource::Generated => LibraryTitle::Generated(title.text),
            MeetingTitleSource::User => LibraryTitle::User(title.text),
        },
    })
}

async fn ownership(
    store: &Store,
    meeting: MeetingId,
    notes_folder: &std::path::Path,
) -> Result<NoteOwnership, StepFault> {
    let stored = store
        .note_projection(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let Some(stored) = stored else {
        // Only a note with no path yet chooses one, so only it needs the held paths.
        let folder = path_text(notes_folder)?;
        let held = store
            .note_paths_held_by_others(meeting, &folder)
            .await
            .map_err(|error| StepFault::store(&error))?;
        return Ok(NoteOwnership {
            paths_held_by_other_notes: held.into_iter().map(PathBuf::from).collect(),
            ..NoteOwnership::default()
        });
    };
    Ok(NoteOwnership {
        note_path: Some(PathBuf::from(stored.note_path)),
        known_note_sha256s: stored
            .known_note_sha256s
            .into_iter()
            .collect::<BTreeSet<_>>(),
        section_sha256s: stored.section_sha256s,
        paths_held_by_other_notes: BTreeSet::new(),
    })
}

/// An edit inside a marked section waits for the user; a failed read or write may pass. A
/// template fault is in the built-in template: `plan` falls back to it from a failing owner
/// template, and `commit` renders nothing.
///
/// The fault text is a fixed sentence per variant, plus the I/O error kind. The error's own text
/// holds the note path, which carries the meeting title, and reasons that quote the owner's note
/// (section names, tag values). The text goes to `jobs.last_error` and the reprocess route's
/// body, and content never reaches either. The note on disk holds the detail.
pub(crate) fn projector_fault(error: &ProjectorError) -> StepFault {
    let (kind, text) = match error {
        ProjectorError::NoteEdited { .. } => {
            return StepFault::edits_refused(
                "note_edited: the owner's edits refused the note write".to_owned(),
            );
        }
        ProjectorError::NoteNameTaken { .. } => (
            FailureKind::NeedsUser,
            "note_name_taken: other files hold the note's plain name and its name with the \
             meeting id"
                .to_owned(),
        ),
        ProjectorError::ReadNote { source, .. } => (
            FailureKind::Transient,
            format!("read_note: the note could not be read ({})", source.kind()),
        ),
        ProjectorError::WriteNote { source, .. } => (
            FailureKind::Transient,
            format!(
                "write_note: the note could not be written ({})",
                source.kind()
            ),
        ),
        ProjectorError::EraseNote { source, .. } => (
            FailureKind::Transient,
            format!(
                "erase_note: the note could not be deleted ({})",
                source.kind()
            ),
        ),
        ProjectorError::Template(_) => (
            FailureKind::NeedsCodeFix,
            "template: the note template did not render".to_owned(),
        ),
        ProjectorError::TemplateMarkers(_) => (
            FailureKind::NeedsCodeFix,
            "template_markers: the note template's section markers do not pair up".to_owned(),
        ),
        ProjectorError::Frontmatter(_) => (
            FailureKind::NeedsCodeFix,
            "frontmatter: the note's frontmatter could not be written".to_owned(),
        ),
    };
    StepFault::of_kind(kind, text)
}

/// The note as revisions: the render, then each correction it replayed.
async fn record_revisions(
    store: &Store,
    meeting: MeetingId,
    rendered_markdown: &str,
    corrections: &[StoredCorrection],
) -> Result<(), StepFault> {
    let revisions = store
        .record_rendered_note(&RenderedNote {
            meeting,
            rendered_markdown,
            corrections,
            keeps_shape: &changes_only_section_text,
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    let outcome = match revisions {
        RenderedNoteOutcome::Appended => "revisions_appended",
        RenderedNoteOutcome::Unchanged => "revisions_unchanged",
        RenderedNoteOutcome::MeetingDeleted => "meeting_deleted",
        RenderedNoteOutcome::CorrectionsChanged => {
            // The retry renders with the new correction, so the file and the revisions agree.
            return Err(StepFault::of_kind(
                FailureKind::Transient,
                "a correction arrived during the render".to_owned(),
            ));
        }
    };
    tracing::info!(pipeline.outcome = outcome, "note revisions recorded");
    Ok(())
}

fn log_rendered(report: RenderReport) {
    tracing::info!(
        pipeline.outcome = report.outcome.as_str(),
        note.status = report.status.as_str(),
        note.bytes_written = report.bytes_written,
        "note rendered"
    );
}
