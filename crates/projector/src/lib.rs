//! Renders a meeting as a markdown note in meeting-capture's format and writes it so the user's
//! edits survive every rerun.
//!
//! The note has marked sections, `%% mc:begin <name> %%` to `%% mc:end <name> %%`. lifefs owns
//! the text between the markers and the frontmatter keys in the key list. The user owns
//! everything else. A write splices a fresh render into the file on disk, and it refuses to
//! overwrite an edit inside a marked section.
//!
//! The crate reads no store, clock or settings. The caller passes the notes folder, the meeting's
//! facts as a `NoteModel`, the `NoteOwnership` it stored last time and the current time.

mod correct;
mod durable_write;
mod erase;
mod error;
mod export;
mod fit;
mod frontmatter;
mod model;
mod note_path;
mod notes_view;
mod ownership;
mod render;
mod section_change;
mod splice;
mod template_file;
mod text;
mod updated_key;
mod views;
mod write;

pub use correct::changes_only_section_text;
pub use erase::erase_file;
pub use error::ProjectorError;
pub use export::{ExportedFile, export_file_name, write_export};
pub use model::{
    ActionItem, CalendarEvent, CalendarMatch, CaptionFix, Citation, Commitment, CommitmentStrength,
    Decision, ExtractedNotes, Extraction, LibraryTitle, NoteModel, NoteTemplate, OpenQuestion,
    RecordingLinks, RecordingPart, VideoLink,
};
pub use ownership::{EditPolicy, NoteOwnership, OwnershipUpdate, SectionName, WriteScope};
pub use render::{BUILT_IN_TEMPLATE, check_template, render_note};
pub use section_change::{SectionChange, section_change};
pub use template_file::{owner_template_path, read_owner_template};
pub use write::{NotePlan, Projection, WriteOutcome, plan_note, project_note};
