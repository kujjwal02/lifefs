//! What the store keeps about a note between writes, and what a write hands back to be kept. The
//! projector never reads the store: the caller loads `NoteOwnership` before a write and saves the
//! `OwnershipUpdate` after it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The note lifefs wrote last, as the store holds it.
#[derive(Debug, Clone, Default)]
pub struct NoteOwnership {
    /// `None` until a first write chose a path. Later writes use the stored path even when the
    /// user moved or renamed the title.
    pub note_path: Option<PathBuf>,
    /// SHA-256 of every whole note lifefs wrote or started to write, so a crash between the write
    /// and the store update leaves the note recognisable. Empty for a note never written.
    pub known_note_sha256s: BTreeSet<String>,
    /// SHA-256 of each section as lifefs last wrote it, by name. A section whose text on disk
    /// differs was edited by the user.
    pub section_sha256s: BTreeMap<String, String>,
    /// Paths other meetings' notes hold in the store. A path chosen for a new note skips them
    /// even when the file is gone, because the store allows one note per path.
    pub paths_held_by_other_notes: BTreeSet<PathBuf>,
}

/// The hashes to store once a write is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnershipUpdate {
    /// The whole note was written. Store its hash among the known ones, and its sections.
    WholeNote {
        note_sha256: String,
        section_sha256s: BTreeMap<String, String>,
    },
    /// One section was written into an edited note. Store only that section's hash: the note as
    /// a whole still counts as edited, so a later full write still refuses to overwrite edits.
    OneSection {
        name: &'static str,
        section_sha256: String,
    },
}

/// Whether a write may replace text the user edited inside a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditPolicy {
    /// Refuse with `NoteEdited` and leave the note as it is.
    Keep,
    /// Replace the note with the fresh render. The user chose to discard their edits to the
    /// file. The caller's `correct` still runs on the render, so corrections the store keeps
    /// survive (decision 76). A file lifefs did not write is still refused.
    Overwrite,
}

/// What a write puts into the note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteScope {
    /// Every section, and the frontmatter.
    WholeNote,
    /// One section, and the frontmatter. Every other section stays as it is on disk.
    OneSection(SectionName),
}

/// The ten sections of a note, in template order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionName {
    Details,
    Recording,
    /// The owner's own notes. The owner edits them in the app, never through a note correction.
    YourNotes,
    Summary,
    Decisions,
    ActionItems,
    OpenQuestions,
    MyCommitments,
    CaptionFixes,
    Transcript,
}

impl SectionName {
    const ALL: [Self; 10] = [
        Self::Details,
        Self::Recording,
        Self::YourNotes,
        Self::Summary,
        Self::Decisions,
        Self::ActionItems,
        Self::OpenQuestions,
        Self::MyCommitments,
        Self::CaptionFixes,
        Self::Transcript,
    ];

    /// The section with this marker name. `None` for a name only an owner's template uses.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|section| section.as_str() == name)
    }

    /// The name inside the `%% mc:begin <name> %%` marker.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Details => "details",
            Self::Recording => "recording",
            Self::YourNotes => "your-notes",
            Self::Summary => "summary",
            Self::Decisions => "decisions",
            Self::ActionItems => "action-items",
            Self::OpenQuestions => "open-questions",
            Self::MyCommitments => "my-commitments",
            Self::CaptionFixes => "caption-fixes",
            Self::Transcript => "transcript",
        }
    }
}
