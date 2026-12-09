//! Which marked sections a fresh render changes against the note lifefs wrote last. A render that
//! the owner's edits refuse can still write the one section that changed, as meeting-capture did
//! for a new recording link, and a render that changes no section has nothing to write.

use jiff::Timestamp;

use crate::error::ProjectorError;
use crate::model::NoteModel;
use crate::ownership::{NoteOwnership, SectionName};
use crate::render::render_note;
use crate::splice;

/// The sections a fresh render changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionChange {
    /// Every section holds what lifefs wrote last.
    NoSection,
    One(SectionName),
    /// More than one section, or one that only an owner's template names.
    Several,
}

/// Compares the render, after `correct`, with the section hashes in `ownership`. A section the
/// store holds no hash for counts as changed.
///
/// # Errors
///
/// Returns `Template` when the render fails, and `TemplateMarkers` when its markers do not line
/// up after `correct`.
pub fn section_change(
    note: &NoteModel,
    ownership: &NoteOwnership,
    now: Timestamp,
    correct: &dyn Fn(&str) -> String,
) -> Result<SectionChange, ProjectorError> {
    let rendered = correct(&render_note(note, now)?);
    let fresh = splice::section_sha256s(&rendered).map_err(ProjectorError::TemplateMarkers)?;
    let mut changed = fresh
        .iter()
        .filter(|(name, sha256)| ownership.section_sha256s.get(*name) != Some(*sha256))
        .map(|(name, _)| name.as_str());
    let first = changed.next();
    let second = changed.next();
    Ok(match (first, second) {
        (None, _) => SectionChange::NoSection,
        (Some(name), None) => {
            SectionName::named(name).map_or(SectionChange::Several, SectionChange::One)
        }
        (Some(_), Some(_)) => SectionChange::Several,
    })
}
