//! Chooses a new meeting's note path: `YYYY/MM/yyyy-mm-dd-hhmm-<title>.md` under the notes folder.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use jiff::Zoned;
use lifefs_core::MeetingId;

use crate::error::ProjectorError;

pub(crate) const UNTITLED_CALL: &str = "Untitled call";

// Long event titles would push paths past Windows' 260-character limit.
const MAX_SLUG_CHARS: usize = 60;

/// The first path with no file, in order: the plain name, then the same with the meeting id, which
/// is unique to the meeting. A path is skipped when a file is there, so a note lifefs does not own
/// is never overwritten. A path in `held_paths` is skipped too: another meeting's stored note
/// owns it, whether or not its file still exists.
pub(crate) fn choose(
    notes_folder: &Path,
    meeting_id: MeetingId,
    started_at: &Zoned,
    title: &str,
    held_paths: &BTreeSet<PathBuf>,
) -> Result<PathBuf, ProjectorError> {
    let month_folder = notes_folder
        .join(started_at.strftime("%Y").to_string())
        .join(started_at.strftime("%m").to_string());
    let date_time = started_at.strftime("%Y-%m-%d-%H%M");
    let slug = title_slug(title);
    let file_names = [
        format!("{date_time}-{slug}.md"),
        format!("{date_time}-{slug}-{meeting_id}.md"),
    ];
    for file_name in &file_names {
        let note_path = month_folder.join(file_name);
        if !note_path.exists() && !held_paths.contains(&note_path) {
            return Ok(note_path);
        }
    }
    Err(ProjectorError::NoteNameTaken {
        folder: month_folder,
        file_name: file_names.into_iter().next().unwrap_or_default(),
    })
}

fn title_slug(title: &str) -> String {
    let slug = slug::slugify(title);
    let mut slug = if slug.len() <= MAX_SLUG_CHARS {
        slug
    } else {
        let head = slug.get(..MAX_SLUG_CHARS).unwrap_or(&slug);
        let cut = head.rfind('-').unwrap_or(head.len());
        head.get(..cut).unwrap_or(head).to_owned()
    };
    if slug.is_empty() {
        slug = slug::slugify(UNTITLED_CALL);
    }
    slug
}
