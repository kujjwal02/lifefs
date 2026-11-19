//! Plans and writes a note. A plan holds the exact bytes and the hashes the store must keep, so
//! the caller can record the note's hash before the write, as meeting-capture did: after a crash
//! between the write and the store update, the note on disk is still recognised as lifefs's own.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::durable_write;
use crate::error::ProjectorError;
use crate::model::{NoteModel, TitleSource};
use crate::note_path::{self, NotePlace};
use crate::ownership::{EditPolicy, NoteOwnership, OwnershipUpdate, WriteScope};
use crate::render::render_note;
use crate::splice::{self, SectionsToReplace};
use crate::text::sha256_hex;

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
    place: NotePlace,
    /// The title the note's path is named from.
    title_source: TitleSource,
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
    /// The title `note_path` is named from, for the store to keep.
    pub note_path_title_source: TitleSource,
    pub outcome: WriteOutcome,
    pub ownership_update: OwnershipUpdate,
}

impl NotePlan {
    #[must_use]
    pub fn note_path(&self) -> &Path {
        self.place.path()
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
        match &self.place {
            NotePlace::At(_) => {}
            NotePlace::Moved { from, to } => {
                check_note_unchanged(from, &self.expected_sha256s)?;
                durable_write::move_note(from, to)?;
            }
        }
        if self.outcome != WriteOutcome::Unchanged {
            let path = self.place.path();
            durable_write::write(path, &self.contents, || {
                check_note_unchanged(path, &self.expected_sha256s)
            })?;
        }
        Ok(Projection {
            note_path: self.place.path().to_path_buf(),
            note_path_title_source: self.title_source,
            outcome: self.outcome,
            ownership_update: self.update,
        })
    }
}

/// Plan, then commit, for a caller with no use for the pending hash.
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
    plan_note(notes_folder, note, ownership, scope, edit_policy, now)?.commit()
}

/// Renders the note and fits it to the file on disk. A new note gets a path under `notes_folder`
/// named from its start time and title. An existing one keeps the path in `ownership`, or moves
/// to the captured title's name when lifefs named it from a withheld one. Text the
/// user added outside the markers survives. An edit inside a marked section is refused under
/// `EditPolicy::Keep`.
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
) -> Result<NotePlan, ProjectorError> {
    let rendered = render_note(note, now)?;
    let (place, title_source) = note_path::place(notes_folder, note, ownership)?;
    let on_disk = read_note(place.current_path())?;
    let fitted = fit(
        place.path(),
        ownership,
        &rendered,
        on_disk.as_deref(),
        scope,
        edit_policy,
    )?;
    let mut expected_sha256s = ownership.known_note_sha256s.clone();
    expected_sha256s.extend(fitted.edited_sha256);

    let Some(on_disk) = on_disk else {
        return Ok(NotePlan {
            place,
            title_source,
            contents: fitted.contents,
            outcome: WriteOutcome::Created,
            update: fitted.update,
            expected_sha256s,
        });
    };
    // The `updated` date moves every day, so a note that changed in nothing else is left alone:
    // a reprocess then writes 0 bytes whatever the day.
    if without_updated_key(&on_disk) == without_updated_key(&fitted.contents) {
        let update = match fitted.update {
            OwnershipUpdate::WholeNote {
                section_sha256s, ..
            } => OwnershipUpdate::WholeNote {
                note_sha256: sha256_hex(on_disk.as_bytes()),
                section_sha256s,
            },
            one_section @ OwnershipUpdate::OneSection { .. } => one_section,
        };
        return Ok(NotePlan {
            place,
            title_source,
            contents: on_disk,
            outcome: WriteOutcome::Unchanged,
            update,
            expected_sha256s,
        });
    }
    Ok(NotePlan {
        place,
        title_source,
        contents: fitted.contents,
        outcome: WriteOutcome::Updated,
        update: fitted.update,
        expected_sha256s,
    })
}

/// The note on disk, or `None` when no file is there.
fn read_note(path: &Path) -> Result<Option<String>, ProjectorError> {
    match std::fs::read_to_string(path) {
        Ok(on_disk) => Ok(Some(on_disk)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ProjectorError::ReadNote {
            path: path.to_path_buf(),
            source,
        }),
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
    match edit_policy {
        EditPolicy::Overwrite => return whole_note(rendered.to_owned(), Some(on_disk_sha256)),
        EditPolicy::Keep => {}
    }
    let known = &ownership.known_note_sha256s;
    if known.is_empty() {
        return Err(note_edited(
            "a note that lifefs did not write is already at this path".to_owned(),
        ));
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

/// The note with its frontmatter `updated` line removed.
fn without_updated_key(note: &str) -> String {
    let Some(rest) = note.strip_prefix("---\n") else {
        return note.to_owned();
    };
    let Some(end) = rest.find("\n---\n") else {
        return note.to_owned();
    };
    let (frontmatter, body) = rest.split_at(end);
    let kept: String = frontmatter
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("updated:"))
        .collect();
    format!("---\n{kept}{body}")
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
