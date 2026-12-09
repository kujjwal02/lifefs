//! The precondition of a fragment delete. A fragment goes only when all of these hold, the
//! caller holding the folder (`finalize.lock`) and its `archive.lock`:
//!
//! 1. The finalize record's last run wrote `call.mp4` from `audio.json` and `video.json` as they
//!    are now, and `call.mp4` is there: `finalize_standing` is `Written`, the check
//!    `needs_finalize` trusts. So the plan made now is the plan the mux wrote.
//! 2. The media manifest lists no fragment (an mc import's fragments are the archive's).
//! 3. `call.mp4` is a regular file, not a symlink, and not empty. Its size equals the finalize
//!    record's `call_file_bytes` and the media manifest's, and its SHA-256 equals the media
//!    manifest's: the file is the one finalize wrote and measured.
//! 4. The media manifest says `call.mp4` holds video.
//! 5. A segment is released only when the plan places a part of it, has no skip entry for it
//!    but `Empty`, and the finalize record shows each of its placed parts written whole: the mux
//!    appended frames from the part's first frame to within one frame of its planned length. A
//!    reader that ends a part early with no error writes a short span, and the segment stays.
//!    A part the mux encoded again, into the first part's codec and size, also keeps its
//!    segment: `call.mp4` holds only a lossy copy of those frames.
//! 6. Each file to delete is a placed part's init or fragment, a regular file directly in a real
//!    `NNN-video` folder directly in the call folder.
//! 7. Each `video.json` segment names the folder of its own number, and no two name one folder.
//!    The plan keys segments by record number and the purge keys folders by name, so a record
//!    whose folder and number disagree could make the purge delete another segment's frames.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use lifefs_core::call_media::{MediaFile, MediaManifest, MediaRole, Sha256Hex, VideoPresence};
use sha2::{Digest as _, Sha256};

use super::FragmentsKept;
use crate::plan::{CallTimeline, SkipReason, plan_folder};
use crate::outcome::{PartEncoding, WrittenVideoPart};
use crate::plan::PlacedPart;
use crate::record::WrittenRun;
use crate::{InputTrack, OUTPUT_FILE_NAME};

const HASH_BLOCK_BYTES: usize = 1 << 20;

/// The files a pass may delete, by segment folder.
#[derive(Debug)]
pub(super) struct Releasable {
    pub(super) segments: Vec<SegmentFiles>,
    /// Segments with a skip entry: their folders stay whole.
    pub(super) unplaced_segments: Vec<u32>,
}

#[derive(Debug)]
pub(super) struct SegmentFiles {
    pub(super) folder: PathBuf,
    pub(super) files: BTreeSet<PathBuf>,
}

/// # Errors
/// The reason the fragments stay when any check fails.
pub(super) fn releasable(
    folder: &Path,
    manifest: &MediaManifest,
) -> Result<Releasable, FragmentsKept> {
    if manifest
        .files
        .iter()
        .any(|file| file.role == MediaRole::VideoFragment)
    {
        return Err(FragmentsKept::FragmentsInManifest);
    }
    let CallFileHolds {
        timeline,
        placement: Placement {
            released, unplaced, ..
        },
    } = call_file_holds(folder, manifest)?;
    let unplaced_segments: Vec<u32> = unplaced.into_iter().collect();
    if released.is_empty() {
        return Ok(Releasable {
            segments: Vec::new(),
            unplaced_segments,
        });
    }
    check_call_file_on_disk(folder, manifest)?;
    let segments = segment_files(folder, &timeline, &released)?;
    Ok(Releasable {
        segments,
        unplaced_segments,
    })
}

/// The segments of a plan, by whether `call.mp4` holds every fragment of them.
struct Placement {
    /// The plan places a part of the segment and skips none of its video but as empty, and the
    /// mux wrote each placed part of it whole.
    released: BTreeSet<u32>,
    /// The plan skips some of the segment's video as more than empty, or the mux wrote a placed
    /// part of it short, not at all, or encoded again.
    unplaced: BTreeSet<u32>,
    /// The plan places no part of the segment and skips its video only as empty: it holds no
    /// frame. A release pass leaves its folder; the media purge deletes it.
    frameless: BTreeSet<u32>,
}

fn placement(timeline: &CallTimeline, written_video: &[WrittenVideoPart]) -> Placement {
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

/// The plan of a folder whose `call.mp4`, as the finalize record and `manifest` describe it,
/// holds every frame of the `released` segments.
struct CallFileHolds {
    timeline: CallTimeline,
    placement: Placement,
}

/// The one answer to which segments `call.mp4` holds, for the release pass and the media purge.
/// Checks 1, 4 and 5, and the half of check 3 that ties the finalize record to `manifest`: the
/// record's `call_file_bytes` equals the manifest's. The other half, that the file on disk is the
/// manifest's, is the caller's: the release pass hashes it, and the media purge's gate hashed it
/// against the manifest and Drive.
fn call_file_holds(
    folder: &Path,
    manifest: &MediaManifest,
) -> Result<CallFileHolds, FragmentsKept> {
    let run = crate::record::written_run(folder).ok_or(FragmentsKept::NotFinalized)?;
    holds_of_run(folder, manifest, &run)
}

/// [`call_file_holds`] for the `run` that wrote `call.mp4`.
fn holds_of_run(
    folder: &Path,
    manifest: &MediaManifest,
    run: &WrittenRun,
) -> Result<CallFileHolds, FragmentsKept> {
    check_segment_folder_names(folder)?;
    let timeline = plan_folder(folder).map_err(|_| FragmentsKept::LocalFault)?;
    let placement = placement(&timeline, &run.written_video);
    if !placement.released.is_empty() {
        if manifest.video == VideoPresence::None {
            return Err(FragmentsKept::NoVideoInCallFile);
        }
        check_recorded_size(manifest, run.call_file_bytes)?;
    }
    Ok(CallFileHolds {
        timeline,
        placement,
    })
}

/// Check 7: every segment record's folder is `NNN-video` of its own number, once.
fn check_segment_folder_names(folder: &Path) -> Result<(), FragmentsKept> {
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

/// The segments with no frame outside `call.mp4`, by the checks of [`call_file_holds`]: those it
/// holds every fragment of, and those that hold no frame. The media purge keeps every other
/// segment folder while the video purge switch is off, a folder `video.json` does not list
/// among them.
///
/// # Errors
/// The reason no segment can be counted as held: then the purge keeps every folder.
pub(super) fn segments_in_call_file(
    folder: &Path,
    manifest: &MediaManifest,
) -> Result<BTreeSet<u32>, FragmentsKept> {
    call_file_holds(folder, manifest).map(held_segments)
}

/// [`segments_in_call_file`] for a `call.mp4` a media purge deleted after its verified Drive
/// copy (decision 119). The checks are the same, read from the finalize record of the run that
/// wrote it and from `manifest`, the manifest whose `call.mp4` the archive receipt verified.
///
/// # Errors
/// The reason no segment can be counted as held: `NotFinalized` when the record is not of the
/// run that wrote `call.mp4` from today's manifests, as when a segment came after the finalize.
pub(super) fn segments_in_deleted_call_file(
    folder: &Path,
    manifest: &MediaManifest,
) -> Result<BTreeSet<u32>, FragmentsKept> {
    let run = crate::record::written_run_of_deleted_call_file(folder)
        .ok_or(FragmentsKept::NotFinalized)?;
    holds_of_run(folder, manifest, &run).map(held_segments)
}

fn held_segments(holds: CallFileHolds) -> BTreeSet<u32> {
    let Placement {
        released,
        frameless,
        ..
    } = holds.placement;
    released.union(&frameless).copied().collect()
}

/// The manifest lists `call.mp4` with the size the finalize record measured.
fn check_recorded_size(
    manifest: &MediaManifest,
    recorded_bytes: Option<u64>,
) -> Result<(), FragmentsKept> {
    let listed = listed_call_file(manifest)?;
    if recorded_bytes.is_none_or(|bytes| bytes == listed.bytes) {
        Ok(())
    } else {
        Err(FragmentsKept::CallFileChanged)
    }
}

fn listed_call_file(manifest: &MediaManifest) -> Result<&MediaFile, FragmentsKept> {
    manifest
        .files
        .iter()
        .find(|file| file.relative_path.as_str() == OUTPUT_FILE_NAME)
        .ok_or(FragmentsKept::CallFileChanged)
}

/// `call.mp4` on disk is the manifest's: a regular file of its size and SHA-256.
fn check_call_file_on_disk(folder: &Path, manifest: &MediaManifest) -> Result<(), FragmentsKept> {
    let path = folder.join(OUTPUT_FILE_NAME);
    let metadata = std::fs::symlink_metadata(&path).map_err(|_| FragmentsKept::LocalFault)?;
    if !metadata.file_type().is_file() || metadata.len() == 0 {
        return Err(FragmentsKept::CallFileNotRegular);
    }
    let listed = listed_call_file(manifest)?;
    if listed.bytes != metadata.len() {
        return Err(FragmentsKept::CallFileChanged);
    }
    if sha256_of(&path).map_err(|_| FragmentsKept::LocalFault)? != listed.sha256 {
        return Err(FragmentsKept::CallFileChanged);
    }
    Ok(())
}

fn sha256_of(path: &Path) -> std::io::Result<Sha256Hex> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0_u8; HASH_BLOCK_BYTES];
    loop {
        let read_bytes = file.read(&mut block)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(block.get(..read_bytes).unwrap_or_default());
    }
    Ok(Sha256Hex::of_digest(&hasher.finalize().into()))
}

/// The init and fragment files of each released segment's placed parts.
fn segment_files(
    folder: &Path,
    timeline: &CallTimeline,
    released: &BTreeSet<u32>,
) -> Result<Vec<SegmentFiles>, FragmentsKept> {
    let mut segments: Vec<SegmentFiles> = Vec::new();
    for part in timeline
        .parts
        .iter()
        .filter(|part| released.contains(&part.segment))
    {
        for file in std::iter::once(&part.init).chain(&part.fragments) {
            let Some(segment_folder) = checked_segment_folder(folder, file)? else {
                continue;
            };
            match segments
                .iter_mut()
                .find(|segment| segment.folder == segment_folder)
            {
                Some(segment) => {
                    segment.files.insert(file.clone());
                }
                None => segments.push(SegmentFiles {
                    folder: segment_folder,
                    files: BTreeSet::from([file.clone()]),
                }),
            }
        }
    }
    Ok(segments)
}

/// The segment folder of `file`, when `file` is a regular file or gone (a killed pass deleted
/// it), directly in a real `NNN-video` folder directly in `folder`. `None` when the segment
/// folder is gone: a pass whose record write failed deleted it with its last fragment, so the
/// segment is released already.
fn checked_segment_folder(folder: &Path, file: &Path) -> Result<Option<PathBuf>, FragmentsKept> {
    let segment_folder = file.parent().ok_or(FragmentsKept::UnsafePath)?;
    let is_segment_name = segment_folder
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(video_capture::segment_number_of_folder)
        .is_some();
    if segment_folder.parent() != Some(folder) || !is_segment_name {
        return Err(FragmentsKept::UnsafePath);
    }
    let folder_metadata = match std::fs::symlink_metadata(segment_folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(FragmentsKept::LocalFault),
    };
    if !folder_metadata.file_type().is_dir() {
        return Err(FragmentsKept::UnsafePath);
    }
    match std::fs::symlink_metadata(file) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(segment_folder.to_path_buf())),
        Ok(_) => Err(FragmentsKept::UnsafePath),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(Some(segment_folder.to_path_buf()))
        }
        Err(_) => Err(FragmentsKept::LocalFault),
    }
}
