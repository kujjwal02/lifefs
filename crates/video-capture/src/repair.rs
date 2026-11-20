//! Repair of video segments whose writer died before closing them. `AVAssetWriter` holds the
//! fragment it is building in memory, so a `kill -9` loses at most that one, about 2 s. Every
//! fragment before it is whole on disk and listed in the playlist.
//!
//! Repair finishes or deletes each `.partial` file by the writer's order rule, drops playlist
//! lines whose files are gone, adds `#EXT-X-ENDLIST`, brings the segment's fragment list in
//! `video.json` up to the playlist, and marks it `recovered`. It runs under `video.lock`, so a
//! live writer's folder is skipped. A second run finds nothing left to do.

mod segment;

use std::collections::BTreeMap;
use std::path::Path;

use jiff::Timestamp;
use lifefs_core::Platform;
use serde::Serialize;

use self::segment::repair_segment;
use crate::folder_lock::FolderLock;
use crate::manifest::{
    FrameCounts, VideoCodec, VideoManifest, VideoSegmentRecord, VideoSegmentState, VideoSource,
};
use crate::playlist::PLAYLIST_FILE_NAME;
use crate::{
    LOCK_FILE_NAME, MANIFEST_FILE_NAME, VideoWriterError, segment_folder_name,
    segment_number_of_folder,
};

/// What repair found in one call folder.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum VideoFolderRepair {
    /// Another process holds `video.lock`: its video process is recording there.
    Busy,
    /// Every segment was already closed or recovered, or the folder has no video.
    Clean,
    /// The segments repair recovered, as `video.json` now lists them.
    Repaired { segments: Vec<VideoSegmentRecord> },
}

/// Repairs the video segments of one call folder, unless its writer is alive.
///
/// # Errors
///
/// Fails when the folder or its lock cannot be read, or `video.json` is unreadable, from a newer
/// schema or cannot be stored. `video.json` then stays as it was, so the next run tries again.
pub fn repair_folder(folder: &Path) -> Result<VideoFolderRepair, VideoWriterError> {
    if !has_video(folder)? {
        return Ok(VideoFolderRepair::Clean);
    }
    let lock =
        FolderLock::try_take(folder, LOCK_FILE_NAME).map_err(|source| VideoWriterError::Io {
            path: folder.join(LOCK_FILE_NAME),
            source,
        })?;
    let Some(_lock) = lock else {
        tracing::info!(file.directory = %folder.display(), "video.repair_folder_busy");
        return Ok(VideoFolderRepair::Busy);
    };
    repair_locked(folder)
}

/// Whether the folder holds anything of the video process, so a folder with audio alone gets no
/// `video.lock`.
fn has_video(folder: &Path) -> Result<bool, VideoWriterError> {
    if folder.join(MANIFEST_FILE_NAME).exists() {
        return Ok(true);
    }
    Ok(!segment_folders(folder)?.is_empty())
}

/// Repairs the folder. The caller holds its lock.
pub(crate) fn repair_locked(folder: &Path) -> Result<VideoFolderRepair, VideoWriterError> {
    let mut manifest = VideoManifest::load_or_new(folder)?;
    let folders = segment_folders(folder)?;
    let repaired_at = Timestamp::now();
    let mut repaired_numbers = Vec::new();

    for segment in manifest
        .segments
        .iter_mut()
        .filter(|segment| segment.state == VideoSegmentState::Open)
    {
        let segment_dir = folder.join(&segment.folder);
        let repair = repair_segment(&segment_dir, segment, repaired_at, false)?;
        segment.state = VideoSegmentState::Recovered;
        segment.repair = Some(repair);
        repaired_numbers.push(segment.number);
    }

    repaired_numbers.extend(repair_unlisted(
        folder,
        &folders,
        &mut manifest,
        repaired_at,
    )?);

    if repaired_numbers.is_empty() {
        return Ok(VideoFolderRepair::Clean);
    }
    manifest.segments.sort_by_key(|segment| segment.number);
    manifest.store(folder)?;
    let segments: Vec<VideoSegmentRecord> = manifest
        .segments
        .into_iter()
        .filter(|segment| repaired_numbers.contains(&segment.number))
        .collect();
    log_recovered(folder, &segments);
    Ok(VideoFolderRepair::Repaired { segments })
}

/// Adds a recovered entry for each segment folder `video.json` never listed: the writer died
/// between creating it and storing the entry, or `video.json` was lost. The other segments say
/// whose call it is. Returns the numbers it added.
fn repair_unlisted(
    folder: &Path,
    folders: &BTreeMap<u32, String>,
    manifest: &mut VideoManifest,
    repaired_at: Timestamp,
) -> Result<Vec<u32>, VideoWriterError> {
    let call_id = manifest
        .segments
        .iter()
        .rev()
        .find_map(|segment| segment.call_id.clone());
    let platform = manifest
        .segments
        .last()
        .map_or(Platform::Other, |segment| segment.platform);
    let mut added = Vec::new();
    for (&number, name) in folders {
        if manifest
            .segments
            .iter()
            .any(|segment| segment.number == number)
        {
            continue;
        }
        let mut segment = unlisted_segment(number, name.clone(), call_id.clone(), platform);
        let repair = repair_segment(&folder.join(name), &mut segment, repaired_at, true)?;
        segment.repair = Some(repair);
        manifest.segments.push(segment);
        added.push(number);
    }
    Ok(added)
}

fn log_recovered(folder: &Path, segments: &[VideoSegmentRecord]) {
    for segment in segments {
        let repair = segment.repair;
        tracing::info!(
            file.directory = %folder.display(),
            segment.number = segment.number,
            call.id = segment.call_id.as_deref(),
            video.fragment_count = segment.fragments.len(),
            repair.partial_fragments_dropped = repair.map(|r| r.partial_fragments_dropped),
            repair.fragments_added = repair.map(|r| r.fragments_added),
            repair.is_rebuilt_from_files = repair.map(|r| r.is_rebuilt_from_files),
            "video.segment_recovered"
        );
    }
}

/// The `NNN-video` folders in the call folder, by number.
pub(crate) fn segment_folders(folder: &Path) -> Result<BTreeMap<u32, String>, VideoWriterError> {
    let io_error = |source| VideoWriterError::Io {
        path: folder.to_owned(),
        source,
    };
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(io_error(error)),
    };
    let mut folders = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if let Some(number) = segment_number_of_folder(&name)
            && entry.file_type().map_err(io_error)?.is_dir()
        {
            folders.insert(number, name);
        }
    }
    Ok(folders)
}

fn unlisted_segment(
    number: u32,
    folder: String,
    call_id: Option<String>,
    platform: Platform,
) -> VideoSegmentRecord {
    debug_assert_eq!(folder, segment_folder_name(number));
    VideoSegmentRecord {
        number,
        audio_segment: None,
        call_id,
        platform,
        // Only a window segment can lack its entry: the app lists a Meet tab segment before it
        // writes any file in it, and both writers list a part before its fragments.
        source: VideoSource::Window,
        state: VideoSegmentState::Recovered,
        folder,
        playlist: PLAYLIST_FILE_NAME.to_owned(),
        codec: VideoCodec::Hevc,
        clock: None,
        closing_clock: None,
        closed_at: None,
        window: None,
        first_host_time_ns: None,
        started_at: None,
        last_host_time_ns: None,
        parts: Vec::new(),
        fragments: Vec::new(),
        gaps: Vec::new(),
        window_changes: Vec::new(),
        frames: FrameCounts::default(),
        stream_rebuilds: 0,
        stopped_by: None,
        playback_latency_ms: None,
        repair: None,
    }
}
