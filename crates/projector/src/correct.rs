//! The caller's text corrections on a fitted note (decision 76). The store keeps each correction
//! an editor made; a render replays them on the fresh note before the write, so the file carries
//! them too. The hashes then describe the corrected note, which the next render reads as
//! lifefs's own.

use crate::ownership::{OwnershipUpdate, SectionName};
use crate::splice::{self, Piece};
use crate::text::sha256_hex;

/// Whether a text correction changed only text inside the note's marked sections, Your notes
/// left out: the frontmatter, the markers, the text between sections and the owner's notes are as
/// they were. A render takes those from the file on disk, so a correction there would be replayed
/// onto itself on every render; a moved marker would make every later render refuse the note
/// (decision 76). The owner's notes come from their own saves, which a correction would
/// contradict. The store counts a correction's old text only where this rule accepts the
/// change, so the same words in Your notes never make a correction ambiguous.
#[must_use]
pub fn changes_only_section_text(before: &str, after: &str) -> bool {
    let your_notes = SectionName::YourNotes.as_str();
    let outside = |note| {
        let (frontmatter, body) = splice::split_frontmatter(note);
        splice::pieces(body).map(|pieces| {
            let kept: Vec<(&str, Option<&str>)> = pieces
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => (*text, None),
                    Piece::Section { name, content } if *name == your_notes => {
                        (*name, Some(*content))
                    }
                    Piece::Section { name, .. } => (*name, None),
                })
                .collect();
            (frontmatter, kept)
        })
    };
    outside(after).is_ok_and(|after| outside(before).is_ok_and(|before| before == after))
}

/// The note as written and the hashes to store, once `correct` has run on `fitted`.
///
/// # Errors
/// The marker error text when a correction broke a section marker.
pub(crate) fn corrected_note(
    fitted: String,
    update: OwnershipUpdate,
    correct: &dyn Fn(&str) -> String,
) -> Result<(String, OwnershipUpdate), String> {
    let corrected = correct(&fitted);
    if corrected == fitted {
        return Ok((fitted, update));
    }
    let mut section_sha256s = splice::section_sha256s(&corrected)?;
    let update = match update {
        OwnershipUpdate::WholeNote {
            section_sha256s: written,
            ..
        } => {
            // A section the user deleted keeps its stored hash, as in the fit.
            for (name, sha256) in written {
                section_sha256s.entry(name).or_insert(sha256);
            }
            OwnershipUpdate::WholeNote {
                note_sha256: sha256_hex(corrected.as_bytes()),
                section_sha256s,
            }
        }
        // A one-section write corrects the render before its fit, so it never comes here.
        OwnershipUpdate::OneSection {
            name,
            section_sha256,
        } => OwnershipUpdate::OneSection {
            name,
            section_sha256: section_sha256s.remove(name).unwrap_or(section_sha256),
        },
    };
    Ok((corrected, update))
}
