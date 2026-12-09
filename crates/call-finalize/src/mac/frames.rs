//! Every frame of a call's video parts, in timeline order, each moved to its timeline time.
//!
//! `AVAssetReader` cannot read an HLS playlist, so each part's init segment and fragments are
//! joined into one fragmented MP4 in the call folder while the part is read, then deleted.
//!
//! Unsafe code: `CoreMedia` copies a sample buffer from a raw timing array, and a track the
//! asset loads on a framework queue moves to this thread.
#![allow(unsafe_code)]

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use cidre::{arc, av, cf, cm, ns, os};

use super::exception_reason;
use super::transcode::{TrackFormat, Transcoder, decoded_frame_settings};
use crate::outcome::{PartEncoding, WrittenVideoPart};
use crate::plan::PlacedPart;
use crate::{FinalizeError, JOINED_PART_PREFIX};

/// Fine enough that moving a frame by any nanosecond offset rounds by under 12 µs.
const VIDEO_TICKS_PER_SECOND: i32 = 90_000;
const TRACK_LOAD_LIMIT: Duration = Duration::from_secs(10);
/// The capture's frame period, for a frame whose duration the file does not state.
const FALLBACK_FRAME_NS: u64 = 1_000_000_000 / 15;

/// Every frame of every part in timeline order, each moved to its timeline time.
pub(super) struct VideoFrames<'a> {
    folder: &'a Path,
    parts: &'a [PlacedPart],
    next_part: usize,
    reader: Option<PartReader>,
    /// The next frame and its timeline time in nanoseconds.
    pub(super) pending: Option<(arc::R<cm::SampleBuf>, u64)>,
    /// The part, timeline time and duration of the `pending` frame.
    pending_place: Option<FramePlace>,
    /// The frames appended so far, by part, in timeline order.
    pub(super) written_parts: Vec<WrittenVideoPart>,
    last_pts_ns: Option<u64>,
    /// Where the last frame stops showing.
    pub(super) end_ns: u64,
    /// The first part's codec and size, which the rest must match or be encoded into.
    track_format: Option<TrackFormat>,
}

impl<'a> VideoFrames<'a> {
    pub(super) fn new(folder: &'a Path, parts: &'a [PlacedPart]) -> Self {
        Self {
            folder,
            parts,
            next_part: 0,
            reader: None,
            pending: None,
            pending_place: None,
            written_parts: Vec::new(),
            last_pts_ns: None,
            end_ns: 0,
            track_format: None,
        }
    }

    /// Loads the next frame into `pending`, or leaves it empty after the last part.
    pub(super) fn advance(&mut self) -> Result<(), FinalizeError> {
        self.pending = None;
        self.pending_place = None;
        loop {
            if self.reader.is_none() {
                let Some(part) = self.parts.get(self.next_part) else {
                    return Ok(());
                };
                self.next_part += 1;
                self.reader = Some(PartReader::open(self.folder, part, self.track_format)?);
            }
            let Some(reader) = self.reader.as_mut() else {
                continue;
            };
            let Some(sample) = reader.next_frame()? else {
                self.reader = None;
                continue;
            };
            let (retimed, pts_ns, duration_ns) = reader.retime(&sample, self.last_pts_ns)?;
            if self.track_format.is_none() {
                self.track_format = retimed.format_desc().and_then(TrackFormat::of);
            }
            self.last_pts_ns = Some(pts_ns);
            self.end_ns = self.end_ns.max(pts_ns + duration_ns);
            self.pending_place = Some(FramePlace {
                segment: reader.segment,
                part: reader.part,
                encoding: if reader.transcoder.is_some() {
                    PartEncoding::ReEncoded
                } else {
                    PartEncoding::Copied
                },
                pts_ns,
                duration_ns,
            });
            self.pending = Some((retimed, pts_ns));
            return Ok(());
        }
    }

    /// Counts the frame just taken from `pending` into its part's written span. The writer
    /// calls it once the frame is appended, so the span holds what `call.mp4` holds.
    pub(super) fn count_appended(&mut self) {
        let Some(place) = self.pending_place.take() else {
            return;
        };
        let end_ns = place.pts_ns + place.duration_ns;
        match self.written_parts.last_mut() {
            Some(written) if written.segment == place.segment && written.part == place.part => {
                written.last_pts_ns = place.pts_ns;
                written.end_ns = written.end_ns.max(end_ns);
                written.frame_count += 1;
            }
            Some(_) | None => self.written_parts.push(WrittenVideoPart {
                segment: place.segment,
                part: place.part,
                first_pts_ns: place.pts_ns,
                last_pts_ns: place.pts_ns,
                end_ns,
                frame_count: 1,
                encoding: place.encoding,
            }),
        }
    }
}

/// Where one frame went on the call timeline, and from which part.
struct FramePlace {
    segment: u32,
    part: u32,
    encoding: PartEncoding,
    pts_ns: u64,
    duration_ns: u64,
}

/// One part's joined file, open for reading. The file goes when the reader does.
struct PartReader {
    segment: u32,
    part: u32,
    joined: PathBuf,
    part_start_ns: u64,
    /// The part's first frame time as its file states it.
    first_file_pts: Option<cm::Time>,
    output: arc::R<av::AssetReaderTrackOutput>,
    reader: arc::R<av::AssetReader>,
    /// The first frame, read to learn the part's format.
    peeked: Option<arc::R<cm::SampleBuf>>,
    /// Set when the part is encoded again into the track's format.
    transcoder: Option<Transcoder>,
    _asset: arc::R<av::UrlAsset>,
}

/// A track the asset handed over on its loading queue.
struct LoadedTrack(arc::R<av::AssetTrack>);

// SAFETY: the loading queue only hands the track over; this thread alone uses it after.
unsafe impl Send for LoadedTrack {}

impl PartReader {
    /// Opens the part to copy its frames as they are, or, when its codec or size differs from
    /// `track_format`, to re-encode them into it.
    fn open(
        folder: &Path,
        part: &PlacedPart,
        track_format: Option<TrackFormat>,
    ) -> Result<Self, FinalizeError> {
        let joined = folder.join(format!(
            "{JOINED_PART_PREFIX}{:03}-{}.mp4",
            part.segment, part.part
        ));
        join_part(&joined, part)?;
        let read_error = |message: String| FinalizeError::PartRead {
            path: joined.clone(),
            message,
        };
        let url = ns::Url::with_fs_path_str(&joined.to_string_lossy(), false);
        let asset = av::UrlAsset::with_url(&url, None)
            .ok_or_else(|| read_error("AVFoundation refused the file".to_owned()))?;
        let track = load_video_track(&asset).map_err(read_error)?;
        let (output, reader) = start_reader(&asset, &track.0, None).map_err(read_error)?;
        let mut part_reader = Self {
            segment: part.segment,
            part: part.part,
            joined: joined.clone(),
            part_start_ns: part.start_ns,
            first_file_pts: None,
            output,
            reader,
            peeked: None,
            transcoder: None,
            _asset: asset.retained(),
        };
        let first = part_reader.next_source()?;
        if let (Some(sample), Some(format)) = (&first, track_format) {
            let is_same_format = sample.format_desc().and_then(TrackFormat::of) == Some(format);
            if !is_same_format {
                part_reader.reader.cancel_reading();
                let settings = decoded_frame_settings();
                let (output, reader) =
                    start_reader(&asset, &track.0, Some(&settings)).map_err(read_error)?;
                part_reader.output = output;
                part_reader.reader = reader;
                part_reader.transcoder = Some(Transcoder::new(format).map_err(read_error)?);
                return Ok(part_reader);
            }
        }
        part_reader.peeked = first;
        Ok(part_reader)
    }

    /// The part's next frame: as the file holds it, or encoded again.
    fn next_frame(&mut self) -> Result<Option<arc::R<cm::SampleBuf>>, FinalizeError> {
        if let Some(sample) = self.peeked.take() {
            return Ok(Some(sample));
        }
        let joined = self.joined.clone();
        let read_error = |message: String| FinalizeError::PartRead {
            path: joined.clone(),
            message,
        };
        loop {
            let Some(transcoder) = self.transcoder.as_mut() else {
                return self.next_source();
            };
            if let Some(sample) = transcoder.take_encoded().map_err(read_error)? {
                return Ok(Some(sample));
            }
            if transcoder.is_flushed {
                return Ok(None);
            }
            let decoded = self.next_source()?;
            let Some(transcoder) = self.transcoder.as_mut() else {
                continue;
            };
            match decoded {
                Some(decoded) => transcoder
                    .encode(&decoded, time_ns(decoded.pts()))
                    .map_err(read_error)?,
                None => transcoder.flush().map_err(read_error)?,
            }
        }
    }

    /// The next frame the reader gives, compressed or decoded as it was opened.
    fn next_source(&mut self) -> Result<Option<arc::R<cm::SampleBuf>>, FinalizeError> {
        loop {
            match self.output.next_sample_buf() {
                Ok(Some(sample)) if sample.num_samples() == 0 => {}
                Ok(Some(sample)) => return Ok(Some(sample)),
                Ok(None) if self.reader.status() == av::AssetReaderStatus::Failed => {
                    return Err(FinalizeError::PartRead {
                        path: self.joined.clone(),
                        message: reader_error(&self.reader),
                    });
                }
                Ok(None) => return Ok(None),
                Err(exception) => {
                    return Err(FinalizeError::PartRead {
                        path: self.joined.clone(),
                        message: exception_reason(exception),
                    });
                }
            }
        }
    }

    /// A copy of the frame at its timeline time, with that time and its duration. Frames keep
    /// their spacing inside the part, since the encoder stamped each with its host time. A part
    /// whose start falls at or before `last_pts_ns` moves whole to one frame after it: track
    /// times must rise, and dropping its first frames would drop the key frame the rest need.
    fn retime(
        &mut self,
        sample: &cm::SampleBuf,
        last_pts_ns: Option<u64>,
    ) -> Result<(arc::R<cm::SampleBuf>, u64, u64), FinalizeError> {
        let read_error = |message: String| FinalizeError::PartRead {
            path: self.joined.clone(),
            message,
        };
        let timing = sample
            .timing_info(0)
            .map_err(|status| read_error(format!("frame timing: {status:?}")))?;
        let duration_ns = u64::try_from(time_ns(timing.duration))
            .ok()
            .filter(|ns| *ns > 0)
            .unwrap_or(FALLBACK_FRAME_NS);
        if self.first_file_pts.is_none()
            && let Some(last) = last_pts_ns
            && self.part_start_ns <= last
        {
            self.part_start_ns = last + duration_ns;
        }
        let first = *self.first_file_pts.get_or_insert(timing.pts);
        let offset_ns = time_ns(timing.pts) - time_ns(first);
        let pts_ns = u64::try_from(i128::from(self.part_start_ns) + offset_ns).unwrap_or(0);
        let pts = scaled_time(pts_ns);
        let moved = cm::SampleTimingInfo {
            duration: timing.duration,
            pts,
            // No B-frames, so each frame decodes when it shows.
            dts: if timing.dts.is_valid() {
                pts
            } else {
                cm::Time::invalid()
            },
        };
        let mut copy = None;
        unsafe {
            CMSampleBufferCreateCopyWithNewTiming(None, sample, 1, &raw const moved, &raw mut copy)
                .result()
                .map_err(|status| read_error(format!("frame copy: {status:?}")))?;
        }
        let copy = copy.ok_or_else(|| read_error("frame copy returned nothing".to_owned()))?;
        Ok((copy, pts_ns, duration_ns))
    }
}

impl Drop for PartReader {
    fn drop(&mut self) {
        self.reader.cancel_reading();
        if let Err(error) = std::fs::remove_file(&self.joined) {
            tracing::warn!(
                // The part's name alone: the call folder's name holds the call key.
                file.path = %self.joined.file_name().unwrap_or_default().display(),
                exception.message = %error,
                "finalize.joined_part_not_removed"
            );
        }
    }
}

/// The part's init segment followed by its fragments: one fragmented MP4.
fn join_part(joined: &Path, part: &PlacedPart) -> Result<(), FinalizeError> {
    let io_error = |path: &Path| {
        let path = path.to_owned();
        move |source| FinalizeError::Io { path, source }
    };
    let mut out = File::create(joined).map_err(io_error(joined))?;
    for source in std::iter::once(&part.init).chain(&part.fragments) {
        let mut input = File::open(source).map_err(io_error(source))?;
        std::io::copy(&mut input, &mut out).map_err(io_error(source))?;
    }
    out.flush().map_err(io_error(joined))
}

/// A reader over the track, started. `None` settings hand frames over compressed.
fn start_reader(
    asset: &av::UrlAsset,
    track: &av::AssetTrack,
    settings: Option<&ns::Dictionary<ns::String, ns::Id>>,
) -> Result<(arc::R<av::AssetReaderTrackOutput>, arc::R<av::AssetReader>), String> {
    let output =
        av::AssetReaderTrackOutput::with_track(track, settings).map_err(exception_reason)?;
    let mut reader =
        av::AssetReader::with_asset(asset).map_err(|error| error.localized_desc().to_string())?;
    reader.add_output(&output).map_err(exception_reason)?;
    match reader.start_reading() {
        Ok(true) => Ok((output, reader)),
        Ok(false) => Err(reader_error(&reader)),
        Err(exception) => Err(exception_reason(exception)),
    }
}

fn load_video_track(asset: &av::UrlAsset) -> Result<LoadedTrack, String> {
    let (done, loaded) = mpsc::sync_channel(1);
    asset.load_tracks_with_media_type_block(av::MediaType::video(), move |tracks, error| {
        let outcome = match (tracks, error) {
            (Some(tracks), _) if !tracks.is_empty() => {
                tracks.get(0).map(LoadedTrack).map_err(exception_reason)
            }
            (_, Some(error)) => Err(error.localized_desc().to_string()),
            _ => Err("the file has no video track".to_owned()),
        };
        // The receiver is gone only once its wait timed out.
        let _unheard = done.try_send(outcome);
    });
    loaded
        .recv_timeout(TRACK_LOAD_LIMIT)
        .map_err(|_| "the video track did not load".to_owned())?
}

fn scaled_time(ns: u64) -> cm::Time {
    let value = i128::from(ns) * i128::from(VIDEO_TICKS_PER_SECOND) / 1_000_000_000;
    cm::Time::new(
        i64::try_from(value).unwrap_or(i64::MAX),
        VIDEO_TICKS_PER_SECOND,
    )
}

fn time_ns(time: cm::Time) -> i128 {
    if time.scale <= 0 {
        return 0;
    }
    i128::from(time.value) * 1_000_000_000 / i128::from(time.scale)
}

fn reader_error(reader: &av::AssetReader) -> String {
    reader.error().map_or_else(
        || format!("status {:?}", reader.status()),
        |error| error.localized_desc().to_string(),
    )
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferCreateCopyWithNewTiming(
        allocator: Option<&cf::Allocator>,
        original: &cm::SampleBuf,
        timing_entry_count: cm::ItemCount,
        timing_array: *const cm::SampleTimingInfo,
        copy_out: *mut Option<arc::R<cm::SampleBuf>>,
    ) -> os::Status;
}
