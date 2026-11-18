//! Call folders (`calls/<call id>/`): the media index and the STT cache. Media files stay where
//! they are until cutover stage 6; the index records where each one is.

use std::path::Path;

use crate::drive::{DriveRecordFile, merge_drive_copies, read_drive_record};
use crate::error::ImportError;
use crate::files::{self, DirEntry};
use crate::records::{
    CallArchive, ImportRecord, MediaFile, MediaIndexRecord, MediaPlacement, MediaRole,
};
use crate::report::ProblemKind;
use crate::selection::StreamFilter;
use crate::sink::ImportSink;
use crate::stt::stt_records;
use crate::writer::Writer;

const STT_FOLDER: &str = "stt";
/// mc's empty scratch folder for an archive run. Holds no media.
const ARCHIVE_SCRATCH_FOLDER: &str = ".drive-archive";

pub(crate) async fn import_calls<S: ImportSink>(
    writer: &mut Writer<'_, S>,
    data_dir: &Path,
    streams: &StreamFilter,
) -> Result<(), ImportError> {
    let calls_dir = data_dir.join("calls");
    let folders: Vec<String> = files::entries_in(&calls_dir)
        .await?
        .into_iter()
        .filter(|entry| entry.is_dir && streams.includes(&entry.name))
        .map(|entry| entry.name)
        .collect();
    let huddle_count = folders
        .iter()
        .filter(|name| name.ends_with("-slack-huddle"))
        .count();
    writer.report.count("calls.folders", folders.len() as u64);
    writer
        .report
        .count("calls.huddle_folders", huddle_count as u64);
    writer
        .report
        .count("calls.meet_folders", (folders.len() - huddle_count) as u64);
    writer.report.count("calls.stt_cache_folders", 0);
    let mut indexes = Vec::with_capacity(folders.len());
    for name in folders {
        let folder = calls_dir.join(&name);
        let entries = files::entries_in(&folder).await?;
        if entries
            .iter()
            .any(|entry| entry.is_dir && entry.name == STT_FOLDER)
        {
            writer.report.count("calls.stt_cache_folders", 1);
            let records = stt_records(writer, &folder.join(STT_FOLDER), &name).await?;
            writer.write(records).await?;
        }
        if let Some(index) = media_index(writer, &folder, &name, &entries).await? {
            indexes.push(ImportRecord::MediaIndex(index));
        }
    }
    writer.write(indexes).await
}

async fn media_index<S>(
    writer: &mut Writer<'_, S>,
    folder: &Path,
    call_folder: &str,
    entries: &[DirEntry],
) -> Result<Option<MediaIndexRecord>, ImportError> {
    let mut local = Vec::new();
    for entry in entries {
        let location = format!("calls/{call_folder}/{}", entry.name);
        match (entry.is_dir, entry.name.as_str()) {
            (true, STT_FOLDER | ARCHIVE_SCRATCH_FOLDER) => {}
            (true, name) if is_video_folder(name) => {
                for inner in files::entries_in(&folder.join(name)).await? {
                    let relative_path = format!("{name}/{}", inner.name);
                    match video_role(&inner) {
                        Some(role) => local.push(local_file(relative_path, role, &inner)),
                        None => unknown_file(writer, format!("{location}/{}", inner.name)),
                    }
                }
            }
            (true, _) => unknown_file(writer, location),
            (false, name) => match file_role(name) {
                FileRole::Media(role) => local.push(local_file(name.to_owned(), role, entry)),
                FileRole::NotMedia => {}
                FileRole::Unknown => unknown_file(writer, location),
            },
        }
    }
    let archive = match read_drive_record(&folder.join("drive.json")).await? {
        DriveRecordFile::Absent => Ok(CallArchive::LocalOnly),
        DriveRecordFile::Read(record) => merge_drive_copies(record, &mut local),
        DriveRecordFile::Unreadable { at } => Err(at),
    };
    let archive = match archive {
        Ok(archive) => archive,
        Err(at) => {
            let location = format!("calls/{call_folder}/drive.json");
            writer
                .report
                .problem(location, ProblemKind::UnexpectedShape { at });
            return Ok(None);
        }
    };
    local.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(Some(MediaIndexRecord {
        call_folder: call_folder.to_owned(),
        archive,
        files: local,
    }))
}

fn unknown_file<S>(writer: &mut Writer<'_, S>, location: String) {
    writer
        .report
        .problem(location, ProblemKind::UnknownCallFile);
}

fn local_file(relative_path: String, role: MediaRole, entry: &DirEntry) -> MediaFile {
    MediaFile {
        relative_path,
        role,
        placement: MediaPlacement::Local {
            size_bytes: entry.size_bytes,
        },
    }
}

enum FileRole {
    Media(MediaRole),
    /// Lock files and Finder metadata.
    NotMedia,
    Unknown,
}

fn file_role(name: &str) -> FileRole {
    match name {
        "call.mp4" => FileRole::Media(MediaRole::CallVideo),
        "audio.json" => FileRole::Media(MediaRole::AudioManifest),
        "video.json" => FileRole::Media(MediaRole::VideoManifest),
        "finalize.json" => FileRole::Media(MediaRole::FinalizeRecord),
        "drive.json" => FileRole::Media(MediaRole::DriveRecord),
        "media-first-seen.json" => FileRole::Media(MediaRole::FirstSeenRecord),
        ".DS_Store" => FileRole::NotMedia,
        _ if Path::new(name)
            .extension()
            .is_some_and(|extension| extension == "lock") =>
        {
            FileRole::NotMedia
        }
        _ => stem_role(name).map_or(FileRole::Unknown, FileRole::Media),
    }
}

/// `<NNN>-mic.wav` or `<NNN>-remote.wav`.
pub(crate) fn stem_role(name: &str) -> Option<MediaRole> {
    let (number, side) = name.split_once('-')?;
    if !is_number(number) {
        return None;
    }
    match side {
        "mic.wav" => Some(MediaRole::MicStem),
        "remote.wav" => Some(MediaRole::RemoteStem),
        _ => None,
    }
}

/// `<NNN>-video`: one HLS segment folder.
fn is_video_folder(name: &str) -> bool {
    name.strip_suffix("-video").is_some_and(is_number)
}

/// `index.m3u8`, `init-<N>.mp4` or `<N>.m4s`.
fn video_role(entry: &DirEntry) -> Option<MediaRole> {
    let name = entry.name.as_str();
    if entry.is_dir {
        return None;
    }
    if name == "index.m3u8" {
        return Some(MediaRole::VideoPlaylist);
    }
    if name
        .strip_prefix("init-")
        .and_then(|rest| rest.strip_suffix(".mp4"))
        .is_some_and(is_number)
    {
        return Some(MediaRole::VideoInit);
    }
    name.strip_suffix(".m4s")
        .is_some_and(is_number)
        .then_some(MediaRole::VideoFragment)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}
