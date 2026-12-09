//! Fits a render to the note on disk: the render spliced into the file, so text the user added
//! outside the sections survives every rerun, and the hashes the store keeps after the write.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::ProjectorError;
use crate::ownership::{EditPolicy, NoteOwnership, OwnershipUpdate, WriteScope};
use crate::splice::{self, SectionsToReplace};
use crate::text::sha256_hex;

pub(crate) struct Fitted {
    pub(crate) contents: String,
    /// The hash of the edited note the splice started from, which the write checks again just
    /// before the rename.
    pub(crate) edited_sha256: Option<String>,
    pub(crate) update: OwnershipUpdate,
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
pub(crate) fn fit(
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
        WriteScope::OneSection(name) => {
            adopt_rendered_section(&mut written, on_disk, &rendered_sections, name.as_str());
            SectionsToReplace::One(name.as_str())
        }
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
    )
    .map_err(note_edited)?;
    Ok(Fitted {
        contents: spliced,
        edited_sha256: Some(on_disk_sha256),
        update,
    })
}

// A one-section write stores no note hash before it writes, so a crash after the write leaves
// the section as lifefs wrote it under an old stored hash. A section on disk that equals the
// render is lifefs's own text, never an owner's edit.
fn adopt_rendered_section(
    written: &mut BTreeMap<String, String>,
    on_disk: &str,
    rendered_sections: &BTreeMap<String, String>,
    name: &str,
) {
    let Some(rendered_sha256) = rendered_sections.get(name) else {
        return;
    };
    // A note whose markers do not line up goes to the splice, which says why.
    let Ok(on_disk_sections) = splice::section_sha256s(&splice::as_written_by_app(on_disk)) else {
        return;
    };
    if on_disk_sections.get(name) == Some(rendered_sha256) {
        written.insert(name.to_owned(), rendered_sha256.clone());
    }
}

// What the store keeps after a splice.
fn ownership_update(
    scope: WriteScope,
    spliced: &str,
    mut section_sha256s: BTreeMap<String, String>,
    written: BTreeMap<String, String>,
    rendered_sections: &BTreeMap<String, String>,
) -> Result<OwnershipUpdate, String> {
    match scope {
        WriteScope::WholeNote => {
            // A section the user deleted keeps its hash, so later reruns leave it out too.
            for (name, sha256) in written {
                if rendered_sections.contains_key(&name) {
                    section_sha256s.entry(name).or_insert(sha256);
                }
            }
            Ok(OwnershipUpdate::WholeNote {
                note_sha256: sha256_hex(spliced.as_bytes()),
                section_sha256s,
            })
        }
        WriteScope::OneSection(name) => {
            let name = name.as_str();
            match (section_sha256s.remove(name), written.get(name)) {
                (Some(section_sha256), _) => Ok(OwnershipUpdate::OneSection {
                    name,
                    section_sha256,
                }),
                // The user deleted the section; it stays deleted and the store keeps its old
                // hash. The note's hash is not stored: its other sections are the user's.
                (None, Some(old_sha256)) => Ok(OwnershipUpdate::OneSection {
                    name,
                    section_sha256: old_sha256.clone(),
                }),
                // Refused, not stored as a whole note: the other sections are the user's.
                (None, None) => Err(format!("the {name} section is missing after the splice")),
            }
        }
    }
}
