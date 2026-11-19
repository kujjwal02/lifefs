//! Chooses a meeting's note path: `YYYY/MM/yyyy-mm-dd-hhmm-<title>.md` under the notes folder.
//! A file lifefs named from a withheld title (a call that started paused, decision 54) moves to
//! the captured title's name once, so the late title renames the one file instead of adding one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use jiff::Zoned;
use lifefs_core::MeetingId;

use crate::error::ProjectorError;
use crate::model::{NoteModel, TitleSource};
use crate::ownership::NoteOwnership;
use crate::views::note_title;

pub(crate) const UNTITLED_CALL: &str = "Untitled call";

// Long event titles would push paths past Windows' 260-character limit.
const MAX_SLUG_CHARS: usize = 60;

/// Where a note's file goes.
#[derive(Debug)]
pub(crate) enum NotePlace {
    /// A new note, or a stored one whose name stays.
    At(PathBuf),
    /// lifefs named the file from a withheld title. It moves to the captured title's name.
    Moved { from: PathBuf, to: PathBuf },
}

impl NotePlace {
    /// Where the note is after the write.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::At(path) | Self::Moved { to: path, .. } => path,
        }
    }

    /// Where the note is now, before any move.
    pub(crate) fn current_path(&self) -> &Path {
        match self {
            Self::At(path) | Self::Moved { from: path, .. } => path,
        }
    }
}

/// The place of the note `ownership` stores, or of a new note, and the title the file's name
/// comes from. Only a name lifefs made from a withheld title moves: other notes link to a note by
/// its file name.
pub(crate) fn place(
    notes_folder: &Path,
    note: &NoteModel,
    ownership: &NoteOwnership,
) -> Result<(NotePlace, TitleSource), ProjectorError> {
    let started_at = note.transcript.started_at.to_zoned(note.time_zone.clone());
    let started_at = &started_at;
    let (meeting_id, title, title_source) = (note.meeting_id, note_title(note), note.title_source);
    let held_paths = &ownership.paths_held_by_other_notes;
    let new_path = || choose(notes_folder, meeting_id, started_at, title, held_paths);
    let Some(stored) = ownership.note_path.as_deref() else {
        return Ok((NotePlace::At(new_path()?), title_source));
    };
    let stored_source = ownership.note_path_title_source;
    let kept = (NotePlace::At(stored.to_path_buf()), stored_source);
    let is_title_captured_since = match (stored_source, title_source) {
        (TitleSource::Withheld, TitleSource::Captured) => true,
        (TitleSource::Withheld | TitleSource::Captured, TitleSource::Withheld)
        | (TitleSource::Captured, TitleSource::Captured) => false,
    };
    let wanted = file_names(notes_folder, meeting_id, started_at, title);
    let is_named_by_lifefs = stored.parent() == Some(wanted.month_folder.as_path())
        && stored
            .file_name()
            .and_then(|file_name| file_name.to_str())
            .is_some_and(|file_name| file_name.starts_with(&wanted.date_time_prefix));
    if !is_title_captured_since || note.legacy_meeting_id.is_some() || !is_named_by_lifefs {
        return Ok(kept);
    }
    if wanted.paths.iter().any(|path| path == stored) {
        return Ok((NotePlace::At(stored.to_path_buf()), title_source));
    }
    if !stored.exists() {
        // A move whose store update was lost left the note under its new name.
        let moved = wanted
            .paths
            .iter()
            .find(|path| holds_meeting(path, meeting_id));
        let path = match moved {
            Some(moved) => moved.clone(),
            None => new_path()?,
        };
        return Ok((NotePlace::At(path), title_source));
    }
    let moved = NotePlace::Moved {
        from: stored.to_path_buf(),
        to: new_path()?,
    };
    Ok((moved, title_source))
}

struct NoteFileNames {
    month_folder: PathBuf,
    date_time_prefix: String,
    paths: [PathBuf; 2],
}

/// The plain name, then the same with the meeting id, which is unique to the meeting.
fn file_names(
    notes_folder: &Path,
    meeting_id: MeetingId,
    started_at: &Zoned,
    title: &str,
) -> NoteFileNames {
    let month_folder = notes_folder
        .join(started_at.strftime("%Y").to_string())
        .join(started_at.strftime("%m").to_string());
    let date_time = started_at.strftime("%Y-%m-%d-%H%M");
    let slug = title_slug(title);
    let paths = [
        month_folder.join(format!("{date_time}-{slug}.md")),
        month_folder.join(format!("{date_time}-{slug}-{meeting_id}.md")),
    ];
    NoteFileNames {
        month_folder,
        date_time_prefix: format!("{date_time}-"),
        paths,
    }
}

// The frontmatter names the meeting in `lifefs_id`, so a file lifefs moved is found by content.
fn holds_meeting(path: &Path, meeting_id: MeetingId) -> bool {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return false;
    };
    let id = meeting_id.to_string();
    contents
        .lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .filter_map(|line| line.strip_prefix("lifefs_id:"))
        .any(|value| value.trim().trim_matches(['"', '\'']) == id)
}

/// The first path with no file, in order: the plain name, then the same with the meeting id, which
/// is unique to the meeting. A path is skipped when a file is there, so a note lifefs does not own
/// is never overwritten. A path in `held_paths` is skipped too: another meeting's stored note
/// owns it, whether or not its file still exists.
fn choose(
    notes_folder: &Path,
    meeting_id: MeetingId,
    started_at: &Zoned,
    title: &str,
    held_paths: &BTreeSet<PathBuf>,
) -> Result<PathBuf, ProjectorError> {
    let NoteFileNames {
        month_folder,
        paths,
        ..
    } = file_names(notes_folder, meeting_id, started_at, title);
    if let Some(free) = paths
        .iter()
        .find(|path| !path.exists() && !held_paths.contains(*path))
    {
        return Ok(free.clone());
    }
    let [plain, _] = paths;
    Err(ProjectorError::NoteNameTaken {
        folder: month_folder,
        file_name: plain
            .file_name()
            .map(|file_name| file_name.to_string_lossy().into_owned())
            .unwrap_or_default(),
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
