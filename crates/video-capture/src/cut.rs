//! The cut at a user Stop (decision 104) for video: each video segment of a call folder ends at
//! the last fragment boundary at or before the Stop, so `call.mp4`, and the archive that uploads
//! it, hold no frame recorded after it. The Stops come from the folder's `stop_cuts.json`
//! ([`stem_writer::held_cuts`]), the record the stem cut reads, with its rule: a Stop cuts each
//! segment recorded before the first resume after it, judged by its first fragment's end.
//!
//! Every fragment starts on a keyframe: the writer ends one on the first keyframe after each 2 s,
//! and a tab fragment is one `moof` from a keyframe. So the cut drops whole fragments and needs
//! no re-encode and no media library. It rewrites the segment's playlist and `video.json`, then
//! deletes the dropped files. It loses up to one fragment, about 2 s, from before the Stop.
//!
//! A fragment's UTC is its part's first frame plus the lengths of the fragments before it in the
//! part, as finalize places it. A window part maps host time to UTC through the segment's own
//! clock reading; finalize may place it by the stems' reading, which agrees within 500 ms, so a
//! window segment is cut 500 ms before the Stop. A
//! fragment with no UTC, and every fragment after it, is dropped: it cannot be shown to end
//! before the Stop. A segment with no time at all holds no placed frame and is left as it is.

use std::collections::BTreeMap;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use stem_writer::FolderLock;

use crate::manifest::{FragmentRecord, VideoManifest, VideoSegmentRecord, VideoSource};
use crate::playlist::{Playlist, PlaylistEntry};
use crate::repair::{repair_locked, replace_playlist};
use crate::{LOCK_FILE_NAME, MANIFEST_FILE_NAME, VideoWriterError, ms_to_ns};

/// Finalize places a window part by the stems' clock reading when it agrees with the segment's
/// own within this much (`SAME_CLOCK_RUN_NS` in call-finalize), so the cut keeps this margin
/// before the Stop and no frame after it reaches `call.mp4`.
const WINDOW_CLOCK_MARGIN: SignedDuration = SignedDuration::from_millis(500);

/// The cut user Stops made in one video segment.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VideoCut {
    /// The earliest Stop that cut the segment, on the Mac's clock.
    pub at: Timestamp,
    /// Fragments removed from the segment's end.
    pub fragments_dropped: u32,
}

/// What running the held cuts did to one call folder's video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFolderCut {
    /// Another process holds `video.lock`: a video writer records there, or a repair runs.
    Busy,
    /// No cut is held, or every segment already ends by its cut.
    Clean,
    /// At least one segment lost fragments.
    Cut,
}

/// Repairs the folder's video and ends each segment at the cuts held for it. A second run finds
/// nothing to cut.
///
/// # Errors
///
/// Fails when `stop_cuts.json`, `video.json`, the lock or a playlist cannot be read or stored,
/// or a dropped fragment cannot be deleted. A run that failed is repeated whole by the next one.
pub fn run_held_cuts(folder: &Path) -> Result<VideoFolderCut, VideoWriterError> {
    let held = stem_writer::held_cuts(folder).map_err(VideoWriterError::StopRecord)?;
    if held.is_empty() || !folder.join(MANIFEST_FILE_NAME).exists() {
        return Ok(VideoFolderCut::Clean);
    }
    let lock =
        FolderLock::try_take(folder, LOCK_FILE_NAME).map_err(|source| VideoWriterError::Io {
            path: folder.join(LOCK_FILE_NAME),
            source,
        })?;
    let Some(_lock) = lock else {
        return Ok(VideoFolderCut::Busy);
    };
    repair_locked(folder)?;
    let mut manifest = VideoManifest::load_or_new(folder)?;
    let mut is_changed = false;
    for segment in &mut manifest.segments {
        let Some(recorded_at) = first_fragment_end(segment).or(segment.started_at) else {
            continue;
        };
        if let Some(stop) = held.stops_cutting(recorded_at).into_iter().min() {
            let at = match segment.source {
                VideoSource::Window => stop.checked_sub(WINDOW_CLOCK_MARGIN).unwrap_or(stop),
                VideoSource::MeetTab => stop,
            };
            is_changed |= cut_segment(folder, segment, at)?;
        }
    }
    if is_changed {
        manifest.store(folder)?;
    }
    // After the store: a run that died before it left the files, and this one deletes them.
    for segment in manifest
        .segments
        .iter()
        .filter(|segment| segment.cut.is_some())
    {
        delete_unlisted_fragments(&folder.join(&segment.folder), &segment.fragments)?;
    }
    Ok(if is_changed {
        VideoFolderCut::Cut
    } else {
        VideoFolderCut::Clean
    })
}

/// Ends the segment's fragment list and playlist at `at`. Returns whether it dropped any.
fn cut_segment(
    folder: &Path,
    segment: &mut VideoSegmentRecord,
    at: Timestamp,
) -> Result<bool, VideoWriterError> {
    let kept = kept_fragment_count(segment, at);
    if kept == segment.fragments.len() {
        return Ok(false);
    }
    let dropped = u32::try_from(segment.fragments.len() - kept).unwrap_or(u32::MAX);
    segment.fragments.truncate(kept);
    let segment_dir = folder.join(&segment.folder);
    if segment_dir.exists() {
        end_playlist(&segment_dir, segment)?;
    }
    let fragments_dropped = segment
        .cut
        .map_or(0, |cut| cut.fragments_dropped)
        .saturating_add(dropped);
    let at = segment.cut.map_or(at, |cut| cut.at.min(at));
    segment.cut = Some(VideoCut {
        at,
        fragments_dropped,
    });
    tracing::info!(
        segment.number = segment.number,
        cut.fragments_dropped = dropped,
        "video.cut_at_stop"
    );
    Ok(true)
}

/// When the segment's first fragment ends. The Stop rule reads it in place of the segment's
/// start: a tab segment's first fragment may start before the resume it records after, but the
/// tab writer keeps it only when it ends after the audio started again.
fn first_fragment_end(segment: &VideoSegmentRecord) -> Option<Timestamp> {
    let first = segment.fragments.first()?;
    plus_ms(part_start(segment, first.part)?, first.duration_ms)
}

/// How many of the segment's first fragments end by `at`.
fn kept_fragment_count(segment: &VideoSegmentRecord, at: Timestamp) -> usize {
    let mut part_ends: BTreeMap<u32, Timestamp> = BTreeMap::new();
    segment
        .fragments
        .iter()
        .position(|fragment| {
            let start = match part_ends.get(&fragment.part) {
                Some(&end) => Some(end),
                None => part_start(segment, fragment.part),
            };
            let end = start.and_then(|start| plus_ms(start, fragment.duration_ms));
            if let Some(end) = end {
                part_ends.insert(fragment.part, end);
            }
            end.is_none_or(|end| end > at)
        })
        .unwrap_or(segment.fragments.len())
}

/// The UTC of a part's first frame.
fn part_start(segment: &VideoSegmentRecord, number: u32) -> Option<Timestamp> {
    let part = segment.parts.iter().find(|part| part.number == number)?;
    match segment.source {
        VideoSource::Window => {
            let (anchor_host_ns, anchor_at) = match segment.clock {
                Some(clock) => (clock.host_time_ns, clock.utc),
                None => (segment.first_host_time_ns?, segment.started_at?),
            };
            let offset_ns =
                i64::try_from(i128::from(part.first_host_time_ns?) - i128::from(anchor_host_ns))
                    .ok()?;
            anchor_at
                .checked_add(SignedDuration::from_nanos(offset_ns))
                .ok()
        }
        VideoSource::MeetTab => part.first_frame_at,
    }
}

fn plus_ms(at: Timestamp, ms: f64) -> Option<Timestamp> {
    let ns = i64::try_from(ms_to_ns(ms)).ok()?;
    at.checked_add(SignedDuration::from_nanos(ns)).ok()
}

/// Rewrites the playlist with the kept fragments only, and no init after the last of them.
fn end_playlist(segment_dir: &Path, segment: &VideoSegmentRecord) -> Result<(), VideoWriterError> {
    let playlist_path = segment_dir.join(&segment.playlist);
    let text = match std::fs::read_to_string(&playlist_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => {
            return Err(VideoWriterError::Io {
                path: playlist_path,
                source,
            });
        }
    };
    let mut entries: Vec<PlaylistEntry> = Playlist::parse(&text)
        .entries
        .into_iter()
        .filter(|entry| match entry {
            PlaylistEntry::Init { .. } => true,
            PlaylistEntry::Fragment { file, .. } => is_listed(&segment.fragments, file),
        })
        .collect();
    while matches!(entries.last(), Some(PlaylistEntry::Init { .. })) {
        entries.pop();
    }
    let playlist = Playlist {
        entries,
        has_endlist: true,
    };
    replace_playlist(segment_dir, &playlist_path, &playlist)
}

/// Deletes each fragment file of a cut segment that its fragment list no longer holds.
fn delete_unlisted_fragments(
    segment_dir: &Path,
    fragments: &[FragmentRecord],
) -> Result<(), VideoWriterError> {
    let io_error = |path: &Path| {
        let path = path.to_owned();
        move |source| VideoWriterError::Io { path, source }
    };
    let entries = match std::fs::read_dir(segment_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(segment_dir)(error)),
    };
    for entry in entries {
        let entry = entry.map_err(io_error(segment_dir))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_fragment = Path::new(&name)
            .extension()
            .is_some_and(|extension| extension == "m4s");
        if is_fragment && !is_listed(fragments, &name) {
            std::fs::remove_file(entry.path()).map_err(io_error(&entry.path()))?;
        }
    }
    crate::durable::sync_folder(segment_dir)
}

fn is_listed(fragments: &[FragmentRecord], file: &str) -> bool {
    fragments.iter().any(|fragment| fragment.file == file)
}
