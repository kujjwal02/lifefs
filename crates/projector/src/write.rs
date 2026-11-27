//! Plans and writes a note. A plan holds the exact bytes and the hashes the store must keep, so
//! the caller can record the note's hash before the write, as meeting-capture did: after a crash
//! between the write and the store update, the note on disk is still recognised as lifefs's own.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::correct::corrected_note;
use crate::durable_write;
use crate::error::ProjectorError;
use crate::model::NoteModel;
use crate::note_path;
use crate::ownership::{EditPolicy, NoteOwnership, OwnershipUpdate, WriteScope};
use crate::render::render_note;
use crate::splice::{self, SectionsToReplace};
use crate::text::sha256_hex;
use crate::updated_key::{with_updated_line_of, without_updated_key};
use crate::views::note_title;

/// What a write did, or will do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// No file was there.
    Created,
    /// The file changed.
    Updated,
    /// The file already holds this render. Nothing is written.
    Unchanged,
}

/// A rendered note ready to write.
#[derive(Debug)]
pub struct NotePlan {
    path: PathBuf,
    /// The note fitted to the file, before the caller's corrections.
    uncorrected: String,
    contents: String,
    outcome: WriteOutcome,
    update: OwnershipUpdate,
    /// Hashes the file may have when the rename happens. Any other hash means it changed.
    expected_sha256s: BTreeSet<String>,
}

/// The result of a write the caller records in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Projection {
    pub note_path: PathBuf,
    pub outcome: WriteOutcome,
    pub ownership_update: OwnershipUpdate,
}

impl NotePlan {
    #[must_use]
    pub fn note_path(&self) -> &Path {
        &self.path
    }

    /// The note as the render and the fit made it, before the caller's corrections ran.
    #[must_use]
    pub fn uncorrected_contents(&self) -> &str {
        &self.uncorrected
    }

    #[must_use]
    pub fn outcome(&self) -> WriteOutcome {
        self.outcome
    }

    #[must_use]
    pub fn ownership_update(&self) -> &OwnershipUpdate {
        &self.update
    }

    /// The hash to store among the known ones before `commit`. `None` for a one-section write,
    /// which leaves the note counted as edited.
    #[must_use]
    pub fn pending_note_sha256(&self) -> Option<&str> {
        match &self.update {
            OwnershipUpdate::WholeNote { note_sha256, .. } => Some(note_sha256),
            OwnershipUpdate::OneSection { .. } => None,
        }
    }

    /// Writes the note: stage, rename, sync the folder. Writes nothing when the outcome is
    /// `Unchanged`.
    ///
    /// # Errors
    ///
    /// Returns `NoteEdited` when the file changed after the plan was made, and `WriteNote` or
    /// `ReadNote` for a failed read or write.
    pub fn commit(self) -> Result<Projection, ProjectorError> {
        if self.outcome != WriteOutcome::Unchanged {
            let path = &self.path;
            durable_write::write(path, &self.contents, || {
                check_note_unchanged(path, &self.expected_sha256s)
            })?;
        }
        Ok(Projection {
            note_path: self.path,
            outcome: self.outcome,
            ownership_update: self.update,
        })
    }
}

/// Plan, then commit, for a caller with no use for the pending hash and no corrections.
///
/// # Errors
///
/// As [`plan_note`] and [`NotePlan::commit`].
pub fn project_note(
    notes_folder: &Path,
    note: &NoteModel,
    ownership: &NoteOwnership,
    scope: WriteScope,
    edit_policy: EditPolicy,
    now: Timestamp,
) -> Result<Projection, ProjectorError> {
    let keep = |text: &str| text.to_owned();
    plan_note(
        notes_folder,
        note,
        ownership,
        scope,
        edit_policy,
        now,
        &keep,
    )?
    .commit()
}

fn path_for(
    notes_folder: &Path,
    note: &NoteModel,
    ownership: &NoteOwnership,
) -> Result<PathBuf, ProjectorError> {
    if let Some(path) = &ownership.note_path {
        return Ok(path.clone());
    }
    let started_at = note.transcript.started_at.to_zoned(note.time_zone.clone());
    note_path::choose(
        notes_folder,
        note.meeting_id,
        &started_at,
        note_title(note),
        &ownership.paths_held_by_other_notes,
    )
}

/// Renders the note and fits it to the file on disk. A new note gets a path under `notes_folder`
/// named from its start time and title. An existing one keeps the path in `ownership`. Text the
/// user added outside the markers survives. An edit inside a marked section is refused under
/// `EditPolicy::Keep`; `EditPolicy::Overwrite` replaces a note lifefs wrote with the render,
/// edits inside and outside the sections included. `correct` then rewrites the fitted note, such
/// as the store's replay of the editors' corrections; it returns its input to change nothing.
///
/// # Errors
///
/// Returns `NoteEdited` when the user's edits cannot be kept, `NoteNameTaken` when no free path
/// is left for a new note, and `ReadNote`, `Template` or `Frontmatter` for the other failures.
pub fn plan_note(
    notes_folder: &Path,
    note: &NoteModel,
    ownership: &NoteOwnership,
    scope: WriteScope,
    edit_policy: EditPolicy,
    now: Timestamp,
    correct: &dyn Fn(&str) -> String,
) -> Result<NotePlan, ProjectorError> {
    let rendered = render_note(note, now)?;
    let path = path_for(notes_folder, note, ownership)?;
    let on_disk = match std::fs::read_to_string(&path) {
        Ok(on_disk) => Some(on_disk),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => return Err(ProjectorError::ReadNote { path, source }),
    };
    let fitted = fit(
        &path,
        ownership,
        &rendered,
        on_disk.as_deref(),
        scope,
        edit_policy,
    )?;
    let mut expected_sha256s = ownership.known_note_sha256s.clone();
    expected_sha256s.extend(fitted.edited_sha256);
    let uncorrected = fitted.contents.clone();
    let (contents, update) =
        corrected_note(fitted.contents, fitted.update, correct).map_err(|reason| {
            ProjectorError::NoteEdited {
                path: path.clone(),
                reason: format!("a stored correction broke a section marker: {reason}"),
            }
        })?;

    let Some(on_disk) = on_disk else {
        return Ok(NotePlan {
            path,
            uncorrected,
            contents,
            outcome: WriteOutcome::Created,
            update,
            expected_sha256s,
        });
    };
    // The `updated` date moves every day, so a note that changed in nothing else is left alone:
    // a reprocess then writes 0 bytes whatever the day.
    if without_updated_key(&on_disk) == without_updated_key(&contents) {
        return Ok(unchanged(
            path,
            on_disk,
            &uncorrected,
            update,
            expected_sha256s,
        ));
    }
    Ok(NotePlan {
        path,
        uncorrected,
        contents,
        outcome: WriteOutcome::Updated,
        update,
        expected_sha256s,
    })
}

/// The plan for a note whose file already holds this render: it keeps the file's bytes.
fn unchanged(
    path: PathBuf,
    on_disk: String,
    uncorrected: &str,
    update: OwnershipUpdate,
    expected_sha256s: BTreeSet<String>,
) -> NotePlan {
    let update = match update {
        OwnershipUpdate::WholeNote {
            section_sha256s, ..
        } => OwnershipUpdate::WholeNote {
            note_sha256: sha256_hex(on_disk.as_bytes()),
            section_sha256s,
        },
        one_section @ OwnershipUpdate::OneSection { .. } => one_section,
    };
    NotePlan {
        path,
        // The file keeps its date, so the uncorrected note takes the same date.
        uncorrected: with_updated_line_of(&on_disk, uncorrected),
        contents: on_disk,
        outcome: WriteOutcome::Unchanged,
        update,
        expected_sha256s,
    }
}

struct Fitted {
    contents: String,
    /// The hash of the edited note the splice started from, which the write checks again just
    /// before the rename.
    edited_sha256: Option<String>,
    update: OwnershipUpdate,
}

fn whole_note(contents: String, edited_sha256: Option<String>) -> Result<Fitted, ProjectorError> {
    let section_sha256s =
        splice::section_sha256s(&contents).map_err(ProjectorError::TemplateMarkers)?;
    Ok(Fitted {
        update: OwnershipUpdate::WholeNote {
            note_sha256: sha256_hex(contents.as_bytes()),
            section_sha256s,
        },
        contents,
        edited_sha256,
    })
}

// The contents to write: the render spliced into the note on disk, so text the user added outside
// the sections survives every rerun, not only the first.
fn fit(
    path: &Path,
    ownership: &NoteOwnership,
    rendered: &str,
    on_disk: Option<&str>,
    scope: WriteScope,
    edit_policy: EditPolicy,
) -> Result<Fitted, ProjectorError> {
    let note_edited = |reason: String| ProjectorError::NoteEdited {
        path: path.to_path_buf(),
        reason,
    };
    // No file: a new note, or one the user deleted.
    let Some(on_disk) = on_disk else {
        return whole_note(rendered.to_owned(), None);
    };
    let on_disk_sha256 = sha256_hex(on_disk.as_bytes());
    let known = &ownership.known_note_sha256s;
    // Before the policy: the owner's choice discards their edits to a lifefs note, never a file
    // lifefs did not write, such as a note meeting-capture left at the same path (decision 101).
    if known.is_empty() {
        return Err(note_edited(
            "a note that lifefs did not write is already at this path".to_owned(),
        ));
    }
    match edit_policy {
        EditPolicy::Overwrite => return whole_note(rendered.to_owned(), Some(on_disk_sha256)),
        EditPolicy::Keep => {}
    }
    let rendered_sections =
        splice::section_sha256s(rendered).map_err(ProjectorError::TemplateMarkers)?;
    let mut written: BTreeMap<String, String> = ownership.section_sha256s.clone();
    // A note lifefs wrote holds its sections as written, which covers a write that crashed before
    // the store recorded their hashes.
    if known.contains(&on_disk_sha256) {
        written.extend(
            splice::section_sha256s(on_disk)
                .map_err(|reason| note_edited(format!("in the note, {reason}")))?,
        );
    }
    let to_replace = match scope {
        WriteScope::WholeNote => SectionsToReplace::All,
        WriteScope::OneSection(name) => SectionsToReplace::One(name.as_str()),
    };
    let spliced = splice::splice(on_disk, rendered, &written, to_replace).map_err(note_edited)?;
    let section_sha256s = splice::section_sha256s(&spliced)
        .map_err(|reason| note_edited(format!("in the spliced note, {reason}")))?;
    let update = ownership_update(
        scope,
        &spliced,
        section_sha256s,
        written,
        &rendered_sections,
    );
    Ok(Fitted {
        contents: spliced,
        edited_sha256: Some(on_disk_sha256),
        update,
    })
}

// Run just before the rename: the file must still be one lifefs wrote, or the edited note the
// splice started from. A file that appeared since the plan is a change too.
fn check_note_unchanged(
    path: &Path,
    expected_sha256s: &BTreeSet<String>,
) -> Result<(), ProjectorError> {
    match std::fs::read(path) {
        Ok(on_disk) if expected_sha256s.contains(&sha256_hex(&on_disk)) => Ok(()),
        Ok(_) => Err(ProjectorError::NoteEdited {
            path: path.to_path_buf(),
            reason: "it changed while the write was staged; the next run will try again".to_owned(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ProjectorError::ReadNote {
            path: path.to_path_buf(),
            source,
        }),
    }
}

// What the store keeps after a splice.
fn ownership_update(
    scope: WriteScope,
    spliced: &str,
    mut section_sha256s: BTreeMap<String, String>,
    written: BTreeMap<String, String>,
    rendered_sections: &BTreeMap<String, String>,
) -> OwnershipUpdate {
    match scope {
        WriteScope::WholeNote => {
            // A section the user deleted keeps its hash, so later reruns leave it out too.
            for (name, sha256) in written {
                if rendered_sections.contains_key(&name) {
                    section_sha256s.entry(name).or_insert(sha256);
                }
            }
            OwnershipUpdate::WholeNote {
                note_sha256: sha256_hex(spliced.as_bytes()),
                section_sha256s,
            }
        }
        WriteScope::OneSection(name) => match section_sha256s.remove(name.as_str()) {
            Some(section_sha256) => OwnershipUpdate::OneSection {
                name: name.as_str(),
                section_sha256,
            },
            // The user deleted the section; it stays deleted and the store keeps its old hash.
            None => OwnershipUpdate::WholeNote {
                note_sha256: sha256_hex(spliced.as_bytes()),
                section_sha256s: written,
            },
        },
    }
}
