//! Repair of one segment folder: its `.partial` files, its playlist and its fragment list.

use std::path::Path;

use jiff::{SignedDuration, Timestamp};

use crate::durable::final_name_of_partial;
use crate::manifest::{FragmentRecord, VideoRepair, VideoSegmentRecord};
use crate::playlist::{PLAYLIST_FILE_NAME, Playlist, PlaylistEntry};
use crate::{VideoWriterError, ms_to_ns};

/// Settles the segment's partial files, rewrites its playlist with only whole fragments and an
/// end, and makes its fragment list match.
pub(super) fn repair_segment(
    segment_dir: &Path,
    segment: &mut VideoSegmentRecord,
    repaired_at: Timestamp,
    is_rebuilt_from_files: bool,
) -> Result<VideoRepair, VideoWriterError> {
    let playlist_path = segment_dir.join(&segment.playlist);
    let text = match std::fs::read_to_string(&playlist_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(io_error(&playlist_path)(error)),
    };
    let listed = Playlist::parse(&text);
    let partial_fragments_dropped = settle_partials(segment_dir, &listed)?;
    let is_endlist_added = !listed.has_endlist;
    let kept = KeptEntries::walk(segment_dir, segment, listed.entries);
    let fragments_missing = u32::try_from(
        segment
            .fragments
            .iter()
            .filter(|listed| !kept.fragments.iter().any(|kept| kept.file == listed.file))
            .count(),
    )
    .unwrap_or(u32::MAX);
    if std::fs::metadata(segment_dir).is_ok() {
        replace_playlist(segment_dir, &playlist_path, &kept.playlist)?;
    }
    segment.last_host_time_ns = kept.end_ns.or(segment.last_host_time_ns);
    segment.fragments = kept.fragments;
    Ok(VideoRepair {
        repaired_at,
        is_rebuilt_from_files,
        partial_fragments_dropped,
        fragments_added: kept.fragments_added,
        fragments_missing,
        is_endlist_added,
    })
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> VideoWriterError {
    let path = path.to_owned();
    move |source| VideoWriterError::Io { path, source }
}

/// Writes the playlist beside the old one and renames it over, so a crash leaves one whole.
pub(crate) fn replace_playlist(
    segment_dir: &Path,
    playlist_path: &Path,
    playlist: &Playlist,
) -> Result<(), VideoWriterError> {
    let staged_path = segment_dir.join(format!(".{PLAYLIST_FILE_NAME}.repair"));
    std::fs::write(&staged_path, playlist.render())
        .and_then(|()| std::fs::File::open(&staged_path)?.sync_all())
        .map_err(io_error(&staged_path))?;
    std::fs::rename(&staged_path, playlist_path).map_err(io_error(playlist_path))?;
    crate::durable::sync_folder(segment_dir)
}

/// The playlist entries whose files are on disk, and a fragment record for each fragment among
/// them.
struct KeptEntries {
    playlist: Playlist,
    fragments: Vec<FragmentRecord>,
    fragments_added: u32,
    part: u32,
    /// Where the last kept fragment ended, on the host clock.
    end_ns: Option<u64>,
    /// The same in UTC: a Meet tab segment's frames carry UTC instead of host time.
    end_at: Option<Timestamp>,
}

impl KeptEntries {
    fn walk(segment_dir: &Path, segment: &VideoSegmentRecord, entries: Vec<PlaylistEntry>) -> Self {
        let mut kept = Self {
            playlist: Playlist {
                entries: Vec::new(),
                has_endlist: true,
            },
            fragments: Vec::new(),
            fragments_added: 0,
            part: 0,
            end_ns: None,
            end_at: None,
        };
        for entry in entries {
            match &entry {
                PlaylistEntry::Init { file } => {
                    if !segment_dir.join(file).exists() {
                        continue;
                    }
                    kept.start_part(segment, file);
                }
                PlaylistEntry::Fragment { file, duration_ms } => {
                    let Ok(metadata) = std::fs::metadata(segment_dir.join(file)) else {
                        continue;
                    };
                    kept.add_fragment(segment, file, *duration_ms, metadata.len());
                }
            }
            kept.playlist.entries.push(entry);
        }
        kept
    }

    fn start_part(&mut self, segment: &VideoSegmentRecord, init: &str) {
        self.part += 1;
        // A part starts where its first frame is, not where the last part ended: a window
        // change or a stall lies between them.
        let part_record = segment.parts.iter().find(|record| record.init == init);
        self.end_ns = part_record.and_then(|record| record.first_host_time_ns);
        self.end_at = part_record.and_then(|record| record.first_frame_at);
    }

    fn add_fragment(
        &mut self,
        segment: &VideoSegmentRecord,
        file: &str,
        duration_ms: f64,
        bytes: u64,
    ) {
        let known = segment
            .fragments
            .iter()
            .find(|fragment| fragment.file == file)
            .cloned();
        let record = known.unwrap_or_else(|| {
            self.fragments_added += 1;
            FragmentRecord {
                file: file.to_owned(),
                part: self.part,
                // Fragments follow each other with no hole, so one starts where the last ended.
                first_host_time_ns: self.end_ns,
                first_frame_at: self.end_at,
                duration_ms,
                bytes,
            }
        });
        self.end_ns = record
            .first_host_time_ns
            .map(|first| first.saturating_add(ms_to_ns(record.duration_ms)));
        self.end_at = record.first_frame_at.and_then(|first| {
            first
                .checked_add(SignedDuration::from_nanos(
                    i64::try_from(ms_to_ns(record.duration_ms)).ok()?,
                ))
                .ok()
        });
        self.fragments.push(record);
    }
}

/// Finishes each listed `.partial` fragment and deletes the rest. The writer fsyncs a fragment
/// before its playlist line, so a listed partial is whole. Returns how many it deleted.
fn settle_partials(segment_dir: &Path, listed: &Playlist) -> Result<u32, VideoWriterError> {
    let listed_fragments: Vec<&str> = listed
        .entries
        .iter()
        .filter_map(|entry| match entry {
            PlaylistEntry::Fragment { file, .. } => Some(file.as_str()),
            PlaylistEntry::Init { .. } => None,
        })
        .collect();
    let mut partial_fragments_dropped = 0_u32;
    for name in &segment_file_names(segment_dir)? {
        let Some(final_name) = final_name_of_partial(name) else {
            continue;
        };
        let is_listed = listed_fragments.contains(&final_name);
        if !settle_partial(segment_dir, name, final_name, is_listed)? {
            partial_fragments_dropped += 1;
        }
    }
    Ok(partial_fragments_dropped)
}

fn segment_file_names(segment_dir: &Path) -> Result<Vec<String>, VideoWriterError> {
    match std::fs::read_dir(segment_dir) {
        Ok(entries) => Ok(entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(io_error(segment_dir)(error)),
    }
}

/// Finishes one partial when the playlist lists it and its final file is absent, else deletes
/// it. Returns whether it finished. Its lines name the fragment alone: the call folder's name
/// holds the call key, and these lines leave the Mac.
fn settle_partial(
    segment_dir: &Path,
    partial_name: &str,
    final_name: &str,
    is_listed: bool,
) -> Result<bool, VideoWriterError> {
    let partial_path = segment_dir.join(partial_name);
    let final_path = segment_dir.join(final_name);
    if is_listed && !final_path.exists() {
        std::fs::rename(&partial_path, &final_path).map_err(io_error(&final_path))?;
        log_partial_finished(final_name);
        Ok(true)
    } else {
        std::fs::remove_file(&partial_path).map_err(io_error(&partial_path))?;
        log_partial_dropped(partial_name);
        Ok(false)
    }
}

// The log calls live apart because each `tracing` macro counts toward `settle_partial`'s
// complexity limit.
fn log_partial_finished(final_name: &str) {
    tracing::info!(file.path = %final_name, "video.partial_fragment_finished");
}

fn log_partial_dropped(partial_name: &str) {
    tracing::info!(file.path = %partial_name, "video.partial_fragment_dropped");
}
