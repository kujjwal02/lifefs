//! `RenderNote`: the projector's plan, the pending hash stored, the lease confirmed, then the
//! write. A note with no standing extraction is written partial (decision 18). The plan replays
//! the editors' stored corrections on the fresh note, and the store records the render as note
//! revisions (decision 76).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lifefs_core::{FailureKind, InputRevision, MeetingId, PipelineVersion, StepFailure};
use lifefs_extraction::StoredOutcome;
use lifefs_projector::{
    EditPolicy, Extraction, LibraryTitle, NoteModel, NoteOwnership, NotePlan, NoteTemplate,
    OwnershipUpdate, ProjectorError, WriteOutcome, WriteScope, changes_only_section_text,
    plan_note,
};
use lifefs_settings::Settings;
use lifefs_store::{
    MeetingTitleSource, NewNoteWrite, NoteStatus, NoteWriteOutcome, RenderedNote,
    RenderedNoteOutcome, Store, StoredCorrection, reapply_corrections,
};

use crate::extract::note_extraction;
use crate::fault::StepFault;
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
    let plan = plan(
        store,
        &mut model,
        &corrections,
        &step_settings.notes_folder,
        edit_policy,
    )
    .await?;
    let rendered_markdown = plan.uncorrected_contents().to_owned();
    let note_path = path_text(plan.note_path())?;
    if let Some(note_sha256) = plan.pending_note_sha256() {
        store
            .add_pending_note_sha256(meeting, &note_path, note_sha256)
            .await
            .map_err(|error| StepFault::store(&error))?;
    }
    lease.confirm().await.map_err(|lost| StepFault {
        failure: StepFailure::Transient,
        error_text: lost.to_string(),
    })?;
    let on_disk = commit(plan)?;
    store
        .record_note_write(&NewNoteWrite {
            meeting,
            input_revision: revision,
            note_path,
            note_sha256: on_disk.note_sha256,
            section_sha256s: on_disk.section_sha256s,
            status,
            outcome: on_disk.outcome,
            bytes_written: on_disk.bytes_written,
            pipeline_version: pipeline_version.clone(),
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    record_revisions(store, meeting, &rendered_markdown, &corrections).await?;
    let report = RenderReport {
        status,
        outcome: on_disk.outcome,
        bytes_written: on_disk.bytes_written,
    };
    log_rendered(report);
    Ok(report)
}

/// The projector's plan, with the editors' stored corrections replayed on the fresh note. The
/// replay runs under both edit policies: `Overwrite` discards what the owner typed into the file,
/// not the corrections the store keeps (decision 76). An owner's template that fails gives way to
/// the built-in one, so a broken template never costs the note; Settings shows the owner why.
async fn plan(
    store: &Store,
    model: &mut NoteModel,
    corrections: &[StoredCorrection],
    notes_folder: &std::path::Path,
    edit_policy: EditPolicy,
) -> Result<NotePlan, StepFault> {
    let ownership = ownership(store, model.meeting_id, notes_folder).await?;
    let correct = |note: &str| reapply_corrections(note, corrections, &changes_only_section_text);
    let planned = |model: &NoteModel| {
        plan_note(
            notes_folder,
            model,
            &ownership,
            WriteScope::WholeNote,
            edit_policy,
            Timestamp::now(),
            &correct,
        )
    };
    let first = planned(model);
    let is_owner_template_fault = match (&first, &model.template) {
        (
            Err(ProjectorError::Template(_) | ProjectorError::TemplateMarkers(_)),
            NoteTemplate::Owner(_),
        ) => true,
        (Err(_) | Ok(_), NoteTemplate::Owner(_) | NoteTemplate::BuiltIn) => false,
    };
    let plan = if is_owner_template_fault {
        note_template::log_fallback();
        model.template = NoteTemplate::BuiltIn;
        planned(model)
    } else {
        first
    };
    plan.map_err(|error| projector_fault(&error, &model.template))
}

struct NoteOnDisk {
    outcome: NoteWriteOutcome,
    bytes_written: u64,
    note_sha256: String,
    section_sha256s: BTreeMap<String, String>,
}

/// Writes the planned note and returns what to record.
fn commit(plan: NotePlan) -> Result<NoteOnDisk, StepFault> {
    let projection = plan.commit().map_err(|error| projector_fault(&error))?;
    let outcome = match projection.outcome {
        WriteOutcome::Created => NoteWriteOutcome::Created,
        WriteOutcome::Updated => NoteWriteOutcome::Updated,
        WriteOutcome::Unchanged => NoteWriteOutcome::Unchanged,
    };
    let bytes_written = match outcome {
        NoteWriteOutcome::Unchanged => 0,
        NoteWriteOutcome::Created | NoteWriteOutcome::Updated => {
            std::fs::metadata(&projection.note_path)
                .map_err(|error| {
                    StepFault::of_kind(
                        FailureKind::Transient,
                        format!("reading the written note's size: {error}"),
                    )
                })?
                .len()
        }
    };
    let OwnershipUpdate::WholeNote {
        note_sha256,
        section_sha256s,
    } = projection.ownership_update
    else {
        return Err(StepFault::needs_code_fix(
            "a whole-note write returned a one-section update".to_owned(),
        ));
    };
    Ok(NoteOnDisk {
        outcome,
        bytes_written,
        note_sha256,
        section_sha256s,
    })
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
    let time_zone = TimeZone::get(settings.time_zone_in_effect())
        .map_err(|error| StepFault::needs_user(format!("time_zone: {error}")))?;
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

fn path_text(path: &std::path::Path) -> Result<String, StepFault> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| StepFault::needs_user("the note path is not valid UTF-8".to_owned()))
}

/// An edit inside a marked section waits for the user; a failed read or write may pass. A
/// template fault is in the built-in template: `plan` falls back to it from a failing owner
/// template, and `commit` renders nothing.
fn projector_fault(error: &ProjectorError) -> StepFault {
    let kind = match error {
        ProjectorError::NoteEdited { .. } | ProjectorError::NoteNameTaken { .. } => {
            FailureKind::NeedsUser
        }
        ProjectorError::ReadNote { .. }
        | ProjectorError::WriteNote { .. }
        | ProjectorError::EraseNote { .. } => FailureKind::Transient,
        ProjectorError::Template(_)
        | ProjectorError::TemplateMarkers(_)
        | ProjectorError::Frontmatter(_) => FailureKind::NeedsCodeFix,
    };
    StepFault::of_kind(kind, error.to_string())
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
