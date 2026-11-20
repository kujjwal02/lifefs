//! The caller's text corrections on a fitted note (decision 76). The store keeps each correction
//! an editor made; a render replays them on the fresh note before the write, so the file carries
//! them too. The hashes then describe the corrected note, which the next render reads as
//! lifefs's own.

use crate::ownership::OwnershipUpdate;
use crate::splice;
use crate::text::sha256_hex;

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
