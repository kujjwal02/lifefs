//! Markdown export: a note revision written as one file in an export folder.

use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::MeetingId;

use crate::durable_write;
use crate::error::ProjectorError;
use crate::text::sha256_hex;

const IST_OFFSET_S: i64 = 19_800;
const MAX_SLUG_CHARS: usize = 60;
const MEETING_ID_CHARS: usize = 8;

/// One file an export wrote.
#[derive(Debug, Clone)]
pub struct ExportedFile {
    pub path: PathBuf,
    pub sha256_hex: String,
    pub bytes: u64,
}

/// `<IST date>-<title slug>-<meeting id end>-r<revision>.md`. The id keeps two meetings with
/// one title on one day apart. It is the id's last characters: a meeting id is a UUID v7, whose
/// first characters are the clock and match for meetings made close together. The revision
/// gives each revision its own file, so each `projection_files` row describes the file at its
/// path, and a second export of one revision replaces only its own file.
#[must_use]
pub fn export_file_name(
    title: Option<&str>,
    started_at: Timestamp,
    meeting: MeetingId,
    note_revision: u32,
) -> String {
    // The user reads dates in IST; shifting the instant gives the IST calendar date.
    let shifted = started_at
        .checked_add(SignedDuration::from_secs(IST_OFFSET_S))
        .unwrap_or(started_at);
    let date = shifted.to_zoned(TimeZone::UTC).date();
    let slug = title.map(title_slug).filter(|slug| !slug.is_empty());
    let hex: Vec<char> = meeting
        .to_string()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect();
    let id: String = hex
        .get(hex.len().saturating_sub(MEETING_ID_CHARS)..)
        .unwrap_or_default()
        .iter()
        .collect();
    format!(
        "{date}-{}-{id}-r{note_revision}.md",
        slug.as_deref().unwrap_or("untitled")
    )
}

/// Lowercase letters and digits, with one `-` for each run of anything else. A title can hold
/// `/` or `..`, so nothing but these characters reaches the file name.
fn title_slug(title: &str) -> String {
    let mut slug = String::new();
    for character in title.chars().flat_map(char::to_lowercase) {
        if slug.chars().count() >= MAX_SLUG_CHARS {
            break;
        }
        if character.is_alphanumeric() {
            slug.push(character);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// Writes `markdown` to `folder/file_name` in one rename.
///
/// # Errors
/// [`ProjectorError::WriteNote`] when the folder or the file cannot be written.
pub fn write_export(
    folder: &Path,
    file_name: &str,
    markdown: &str,
) -> Result<ExportedFile, ProjectorError> {
    let path = folder.join(file_name);
    durable_write::write(&path, markdown, || Ok(()))?;
    Ok(ExportedFile {
        path,
        sha256_hex: sha256_hex(markdown.as_bytes()),
        bytes: markdown.len() as u64,
    })
}
