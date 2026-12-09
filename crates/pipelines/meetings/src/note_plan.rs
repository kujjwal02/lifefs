//! The render's plan: the whole note, or the one section a fresh render changes in a note the
//! owner edited.

use jiff::Timestamp;
use lifefs_projector::{
    EditPolicy, NoteModel, NoteOwnership, NotePlan, NoteTemplate, ProjectorError, SectionChange,
    WriteScope, changes_only_section_text, plan_note, render_note, section_change,
};
use lifefs_store::{StoredCorrection, reapply_corrections};

use crate::fault::StepFault;
use crate::note_template;
use crate::render::projector_fault;

/// What the render writes.
pub(crate) enum NoteWrite {
    Plan(NotePlan),
    /// The owner edited the note and the fresh render changes none of its sections.
    NothingChanged {
        rendered_markdown: String,
        note_path: std::path::PathBuf,
    },
}

/// The whole-note plan, or, when the owner's edits refuse it, the plan for the one section the
/// render changes (as meeting-capture wrote a new recording link into an edited note). A render
/// that changes several sections of an edited note is refused, and waits for the owner.
pub(crate) fn keeping_edits(
    model: &mut NoteModel,
    ownership: &NoteOwnership,
    corrections: &[StoredCorrection],
    notes_folder: &std::path::Path,
    edit_policy: EditPolicy,
) -> Result<NoteWrite, StepFault> {
    let whole = plan(
        model,
        ownership,
        corrections,
        notes_folder,
        edit_policy,
        WriteScope::WholeNote,
    );
    let refusal = match (whole, edit_policy) {
        (Ok(plan), EditPolicy::Keep | EditPolicy::Overwrite) => return Ok(NoteWrite::Plan(plan)),
        (Err(refusal @ ProjectorError::NoteEdited { .. }), EditPolicy::Keep) => refusal,
        (Err(error), EditPolicy::Keep | EditPolicy::Overwrite) => {
            return Err(projector_fault(&error));
        }
    };
    let correct = |note: &str| reapply_corrections(note, corrections, &changes_only_section_text);
    let change = section_change(model, ownership, Timestamp::now(), &correct)
        .map_err(|error| projector_fault(&error))?;
    match change {
        SectionChange::One(name) => plan(
            model,
            ownership,
            corrections,
            notes_folder,
            edit_policy,
            WriteScope::OneSection(name),
        )
        .map(NoteWrite::Plan)
        .map_err(|error| projector_fault(&error)),
        SectionChange::NoSection => {
            // Only a note on disk can hold edits, and only a note lifefs wrote has a path.
            let Some(note_path) = ownership.note_path.clone() else {
                return Err(projector_fault(&refusal));
            };
            Ok(NoteWrite::NothingChanged {
                rendered_markdown: render_note(model, Timestamp::now())
                    .map_err(|error| projector_fault(&error))?,
                note_path,
            })
        }
        SectionChange::Several => Err(projector_fault(&refusal)),
    }
}

/// The projector's plan, with the editors' stored corrections replayed on the fresh note. The
/// replay runs under both edit policies: `Overwrite` discards what the owner typed into the file,
/// not the corrections the store keeps (decision 76). An owner's template that fails gives way to
/// the built-in one, so a broken template never costs the note; Settings shows the owner why.
fn plan(
    model: &mut NoteModel,
    ownership: &NoteOwnership,
    corrections: &[StoredCorrection],
    notes_folder: &std::path::Path,
    edit_policy: EditPolicy,
    scope: WriteScope,
) -> Result<NotePlan, ProjectorError> {
    let correct = |note: &str| reapply_corrections(note, corrections, &changes_only_section_text);
    let planned = |model: &NoteModel| {
        plan_note(
            notes_folder,
            model,
            ownership,
            scope,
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
    if is_owner_template_fault {
        note_template::log_fallback();
        model.template = NoteTemplate::BuiltIn;
        planned(model)
    } else {
        first
    }
}
