//! Opening a segment: the folder's lock, launch repair, the number check, the segment folder with
//! its playlist header, and the segment's first entry in `video.json`.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::Platform;
use stem_timing::UtcAnchor;

use super::{VideoSegmentWriter, clock_record, utc_timestamp};
use crate::folder_lock::FolderLock;
use crate::manifest::{
    FrameCounts, VideoCodec, VideoManifest, VideoSegmentRecord, VideoSegmentState, VideoSource,
    WindowRecord,
};
use crate::playlist::{self, PLAYLIST_FILE_NAME};
use crate::{
    LOCK_FILE_NAME, SEGMENT_CLOSE_LIMIT, VideoWriterError, highest_segment_number,
    segment_folder_name,
};

/// How long a segment start waits for the folder's lock. A helper the app stopped holds it while
/// it closes, for up to `SEGMENT_CLOSE_LIMIT`, and a repair holds it for a moment.
const LOCK_WAIT: Duration = SEGMENT_CLOSE_LIMIT.saturating_add(Duration::from_secs(1));

/// What a segment start needs.
pub struct SegmentStart<'a> {
    pub folder: &'a Path,
    pub number: u32,
    /// The audio segment open now, which this one pairs with.
    pub audio_segment: u32,
    pub call_id: &'a str,
    pub platform: Platform,
    pub codec: VideoCodec,
    pub source: SegmentSource,
}

/// What records the segment.
pub enum SegmentSource {
    /// A window through `ScreenCaptureKit`, with the host clock read against UTC now.
    Window {
        window: WindowRecord,
        clock: UtcAnchor,
    },
    /// the lifefs extension's tab capture. Chrome stamps frames with UTC, so the segment needs no clock.
    MeetTab,
}

/// The segment folder as `start` created it.
struct SegmentFolder {
    name: String,
    path: PathBuf,
    playlist: File,
}

impl VideoSegmentWriter {
    /// Repairs the folder, then opens the segment: its folder, its playlist and its entry in
    /// `video.json`.
    ///
    /// # Errors
    ///
    /// Fails when another process holds the folder for longer than `LOCK_WAIT`, the number is
    /// taken, the folder cannot be written, or `video.json` is unreadable or from a newer schema.
    pub fn start(start: SegmentStart<'_>) -> Result<Self, VideoWriterError> {
        let folder = start.folder;
        let lock = lock_and_repair(folder)?;
        let mut manifest = VideoManifest::load_or_new(folder)?;
        let highest = highest_segment_number(folder, &manifest)?;
        if start.number <= highest {
            return Err(VideoWriterError::SegmentNumberTaken {
                folder: folder.to_owned(),
                number: start.number,
                highest,
            });
        }
        let segment_folder = create_segment_folder(folder, start.number)?;
        let (number, call_id) = (start.number, start.call_id);
        let (record, clock) = open_record(start, segment_folder.name)?;
        let source = record.source;
        manifest.segments.push(record);
        manifest.store(folder)?;
        tracing::info!(
            file.directory = %folder.display(),
            segment.number = number,
            call.id = call_id,
            video.source = source.as_str(),
            "video.segment_started"
        );
        Ok(Self {
            folder: folder.to_owned(),
            segment_dir: segment_folder.path,
            manifest,
            clock,
            playlist: segment_folder.playlist,
            next_fragment: 1,
            fragments_since_checkpoint: 0,
            _lock: lock,
        })
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> VideoWriterError {
    let path = path.to_owned();
    move |source| VideoWriterError::Io { path, source }
}

/// Takes the folder's lock, waiting up to `LOCK_WAIT`, then repairs what an earlier writer left.
/// A failed repair is logged and does not stop the start.
fn lock_and_repair(folder: &Path) -> Result<FolderLock, VideoWriterError> {
    std::fs::create_dir_all(folder).map_err(io_error(folder))?;
    let lock = FolderLock::take_within(folder, LOCK_FILE_NAME, LOCK_WAIT)
        .map_err(io_error(&folder.join(LOCK_FILE_NAME)))?
        .ok_or_else(|| VideoWriterError::FolderBusy {
            folder: folder.to_owned(),
        })?;
    if let Err(error) = crate::repair::repair_locked(folder) {
        tracing::warn!(
            file.directory = %folder.display(),
            exception.message = %error,
            "video.repair_failed"
        );
    }
    Ok(lock)
}

/// Creates `NNN-video/` and its playlist with the header, both durable.
fn create_segment_folder(folder: &Path, number: u32) -> Result<SegmentFolder, VideoWriterError> {
    let name = segment_folder_name(number);
    let path = folder.join(&name);
    std::fs::create_dir(&path).map_err(io_error(&path))?;
    let playlist_path = path.join(PLAYLIST_FILE_NAME);
    let mut playlist = File::options()
        .create_new(true)
        .append(true)
        .open(&playlist_path)
        .map_err(io_error(&playlist_path))?;
    playlist
        .write_all(playlist::header().as_bytes())
        .and_then(|()| playlist.sync_data())
        .map_err(io_error(&playlist_path))?;
    crate::durable::sync_folder(&path)?;
    Ok(SegmentFolder {
        name,
        path,
        playlist,
    })
}

/// The open segment's entry, with no parts or fragments yet, and the clock it places host times
/// by.
fn open_record(
    start: SegmentStart<'_>,
    folder_name: String,
) -> Result<(VideoSegmentRecord, Option<(UtcAnchor, Timestamp)>), VideoWriterError> {
    let (source, window, clock) = match start.source {
        SegmentSource::Window { window, clock } => {
            let clock_utc = utc_timestamp(clock.utc)?;
            (VideoSource::Window, Some(window), Some((clock, clock_utc)))
        }
        SegmentSource::MeetTab => (VideoSource::MeetTab, None, None),
    };
    let record = VideoSegmentRecord {
        number: start.number,
        audio_segment: Some(start.audio_segment),
        call_id: Some(start.call_id.to_owned()),
        platform: start.platform,
        source,
        state: VideoSegmentState::Open,
        folder: folder_name,
        playlist: PLAYLIST_FILE_NAME.to_owned(),
        codec: start.codec,
        clock: clock.map(|(anchor, utc)| clock_record(anchor, utc)),
        closing_clock: None,
        closed_at: None,
        window,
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
    };
    Ok((record, clock))
}
