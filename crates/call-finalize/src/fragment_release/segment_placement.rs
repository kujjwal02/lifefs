//! Which segments of a finalize plan `call.mp4` holds every frame of, by the plan, the spans
//! the finalize record says the mux wrote, and the segment folders on disk. The checks in
//! `check` ask it; it deletes nothing.

use std::collections::BTreeSet;
use std::path::Path;

use super::FragmentsKept;
use crate::InputTrack;
use crate::outcome::{PartEncoding, WrittenVideoPart};
use crate::plan::{CallTimeline, PlacedPart, SkipReason};

/// In a fragment's name, as `00007.m4s` or its partial `.00007.m4s.partial`.
const FRAGMENT_EXTENSION: &str = ".m4s";

/// The segments of a plan, by whether `call.mp4` holds every fragment of them.
pub(super) struct Placement {
    /// The plan places a part of the segment and skips none of its video but as empty, and the
    /// mux wrote each placed part of it whole.
    pub(super) released: BTreeSet<u32>,
    /// The plan skips some of the segment's video as more than empty, or the mux wrote a placed
    /// part of it short, not at all, or encoded again.
    pub(super) unplaced: BTreeSet<u32>,
    /// The plan places no part of the segment and skips its video only as empty, and its folder
    /// holds no fragment file: it holds no frame. A release pass leaves its folder; the media
    /// purge deletes it.
    pub(super) frameless: BTreeSet<u32>,
}

pub(super) fn placement(timeline: &CallTimeline, written_video: &[WrittenVideoPart]) -> Placement {
    let skipped = timeline
        .skipped
        .iter()
        .filter(|skip| skip.track == InputTrack::Video && skip.reason != SkipReason::Empty)
        .map(|skip| skip.segment);
    let not_copied_whole = timeline
        .parts
        .iter()
        .filter(|part| !is_copied_whole(part, written_video))
        .map(|part| part.segment);
    let unplaced: BTreeSet<u32> = skipped.chain(not_copied_whole).collect();
    let released: BTreeSet<u32> = timeline
        .parts
        .iter()
        .map(|part| part.segment)
        .filter(|segment| !unplaced.contains(segment))
        .collect();
    let frameless = timeline
        .skipped
        .iter()
        .filter(|skip| skip.track == InputTrack::Video)
        .map(|skip| skip.segment)
        .filter(|segment| !unplaced.contains(segment) && !released.contains(segment))
        .collect();
    Placement {
        released,
        unplaced,
        frameless,
    }
}

/// Moves each segment whose record lists no fragment, yet whose folder holds a fragment file, from
/// frameless to unplaced. Such a folder is left by a writer that died after a fragment and
/// before its record, or by a `video.json` restored from an older copy: the files may be the
/// only copy of frames no record names.
pub(super) fn unplace_fragment_folders(folder: &Path, placement: Placement) -> Placement {
    let Placement {
        released,
        mut unplaced,
        frameless,
    } = placement;
    let (with_fragments, frameless): (BTreeSet<u32>, BTreeSet<u32>) =
        frameless.into_iter().partition(|segment| {
            holds_fragment_file(&folder.join(video_capture::segment_folder_name(*segment)))
        });
    unplaced.extend(with_fragments);
    Placement {
        released,
        unplaced,
        frameless,
    }
}

/// Whether `segment_folder` holds a fragment, whole or partial. A folder that does not read
/// counts as holding one, so a doubt keeps it.
fn holds_fragment_file(segment_folder: &Path) -> bool {
    let mut entries = match std::fs::read_dir(segment_folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    entries.any(|entry| match entry {
        Ok(entry) => entry
            .file_name()
            .to_str()
            .is_none_or(|name| name.contains(FRAGMENT_EXTENSION)),
        Err(_) => true,
    })
}

/// Whether the mux appended `part` whole and as captured: its written span covers the planned
/// length to within one frame, the last frame's duration. A part the mux moved later, to start
/// after the part before it, keeps its length, so the span's length is compared, not its end.
fn is_copied_whole(part: &PlacedPart, written_video: &[WrittenVideoPart]) -> bool {
    written_video
        .iter()
        .find(|written| written.segment == part.segment && written.part == part.part)
        .is_some_and(|written| {
            let frame_ns = written.end_ns.saturating_sub(written.last_pts_ns);
            let written_ns = written.end_ns.saturating_sub(written.first_pts_ns);
            written.encoding == PartEncoding::Copied
                && written.frame_count > 0
                && written_ns.saturating_add(frame_ns) >= part.length_ns
        })
}

/// Check 7: every segment record's folder is `NNN-video` of its own number, once.
pub(super) fn check_segment_folder_names(folder: &Path) -> Result<(), FragmentsKept> {
    let video = video_capture::VideoManifest::load_or_new(folder)
        .map_err(|_| FragmentsKept::LocalFault)?;
    let mut named = BTreeSet::new();
    for segment in &video.segments {
        let is_own_folder = segment.folder == video_capture::segment_folder_name(segment.number);
        if !is_own_folder || !named.insert(segment.number) {
            return Err(FragmentsKept::UnsafePath);
        }
    }
    Ok(())
}
