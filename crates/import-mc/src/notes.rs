//! Note ownership: a projection record for each note mc wrote that is still on disk, and a
//! tombstone for each one the user deleted. Hashes come from mc's database only (cutover
//! section 4): recomputing them from disk would turn user edits into app-written text.

use std::path::{Component, Path};

use lifefs_core::PipelineVersion;
use lifefs_core::legacy::LegacyMeetingId;

use crate::digest::Sha256Digest;
use crate::files;
use crate::jobs_db::McRow;
use crate::meetings::{ColumnFault, RowFault, column};
use crate::records::{NoteSection, ProjectionRecord, SectionDigest, TombstoneRecord};
use crate::report::ProblemKind;

pub(crate) enum NoteOwnership {
    Owned(ProjectionRecord),
    Deleted(TombstoneRecord),
}

/// `None` for a row with no note. The only disk read is whether the note file exists.
pub(crate) async fn note_records(
    row: &McRow,
    legacy_id: LegacyMeetingId,
    vault_dir: &Path,
) -> Result<Option<NoteOwnership>, RowFault> {
    let Some(absolute) = row.note_path.as_deref().map(Path::new) else {
        return Ok(None);
    };
    let note_path = vault_relative(absolute, vault_dir)
        .ok_or(RowFault::Problem(ProblemKind::NoteOutsideVault))?;
    if !files::exists(absolute).await.map_err(RowFault::Fatal)? {
        return Ok(Some(NoteOwnership::Deleted(TombstoneRecord {
            legacy_id,
            note_path,
        })));
    }
    let note_sha256 = row
        .note_sha256
        .as_deref()
        .ok_or_else(|| column("note_sha256", "is empty beside a note path"))?;
    Ok(Some(NoteOwnership::Owned(ProjectionRecord {
        legacy_id,
        note_path,
        note_sha256: digest("note_sha256", note_sha256)?,
        pending_note_sha256s: pending_digests(row.pending_note_sha256s.as_deref())?,
        sections: section_digests(row.note_section_sha256s.as_deref())?,
        pipeline_version: PipelineVersion::mc_legacy(),
    })))
}

/// `/`-separated path under the vault, or `None` when the note lies outside it. `strip_prefix`
/// compares components only, so a `..` or `.` after the vault prefix is refused here: the
/// transcript read joins the result to the vault folder.
fn vault_relative(absolute: &Path, vault_dir: &Path) -> Option<String> {
    let relative = absolute.strip_prefix(vault_dir).ok()?;
    let parts: Option<Vec<&str>> = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str(),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect();
    let parts = parts?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn digest(field: &'static str, text: &str) -> Result<Sha256Digest, ColumnFault> {
    Sha256Digest::parse_hex(text)
        .map_err(|_| column(field, "holds a value that is not a SHA-256 hex digest"))
}

/// mc appends each pending hash with a space.
fn pending_digests(text: Option<&str>) -> Result<Vec<Sha256Digest>, ColumnFault> {
    text.unwrap_or_default()
        .split_whitespace()
        .map(|hex| digest("pending_note_sha256s", hex))
        .collect()
}

/// One `<section> <sha256>` per line.
fn section_digests(text: Option<&str>) -> Result<Vec<SectionDigest>, ColumnFault> {
    let field = "note_section_sha256s";
    text.unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (name, hex) = line
                .split_once(' ')
                .ok_or_else(|| column(field, "has a line that is not `<section> <sha256>`"))?;
            let section: NoteSection = name
                .parse()
                .map_err(|_| column(field, "names a section outside the 9 note sections"))?;
            Ok(SectionDigest {
                section,
                sha256: digest(field, hex)?,
            })
        })
        .collect()
}
