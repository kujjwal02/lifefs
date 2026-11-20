//! Frames into the encoder, encoded frames into the muxer, and fragments into the segment.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use capture_protocol::{VideoGapCause, VideoReport};
use video_capture::mac::encoder::{EncodedFrame, Encoder, EncoderOutput, EncoderSink};
use video_capture::mac::muxer::{Muxer, MuxerAppend, MuxerOutput, MuxerSink};
use video_capture::mac::stream::{CapturedFrame, OutputSize};
use video_capture::{FrameTime, VideoCodec, VideoGapRecord};

use super::{Segment, SegmentError};

const PART_FINISH_LIMIT: Duration = Duration::from_secs(5);

pub(super) const FRAME_INTERVAL_NS: u64 = 1_000_000_000 / 15;
/// No new frame for three intervals starts repeats. Two would repeat on normal jitter. A window
/// whose picture does not change gets no new frame at all, so repeats are routine, not a gap.
const REPEAT_AFTER_NS: u64 = FRAME_INTERVAL_NS * 3;
/// A frame further than this past the last one means the process stood still. One sample would
/// then last the whole span, and a fragment over the playlist's 4 s target breaks players, so the
/// part ends at the last frame instead.
const TIME_JUMP_LIMIT_NS: u64 = 1_000_000_000;
/// The stream may deliver up to 16 fps (see `mac::stream`); a frame this soon after the last
/// waits for the next slot, so the output stays at 15 fps.
const MIN_FRAME_SPACING_NS: u64 = FRAME_INTERVAL_NS - 10_000_000;
/// Fragments cut at the first keyframe past 2 s, so a keyframe is forced on that grid.
const KEYFRAME_INTERVAL_NS: u64 = 2_000_000_000;

/// The encoder and muxer of the current part, and what the part needs to start.
pub(super) struct Part {
    encoder: Encoder,
    muxer: Option<Muxer>,
    next_keyframe_ns: u64,
    /// A frame was lost, so the next encode is a keyframe.
    is_keyframe_wanted: bool,
    /// A frame was lost, so the frames after it reference a hole until the next keyframe.
    is_awaiting_keyframe: bool,
}

impl Part {
    /// Starts the part's muxer at its first frame, and returns what its init is written with.
    fn start_muxer(
        &mut self,
        first: &EncodedFrame,
        outputs: &Sender<MuxerOutput>,
    ) -> Result<PartStart, SegmentError> {
        let sink_channel = outputs.clone();
        let sink: MuxerSink = Arc::new(move |output| {
            let _unheard = sink_channel.send(output);
        });
        let muxer =
            Muxer::start(first, sink).map_err(|error| SegmentError::Encoder(error.to_string()))?;
        self.muxer = Some(muxer);
        Ok(PartStart {
            codec: self.encoder.readback.codec,
            size: self.encoder.size,
            first_host_time_ns: first.host_time_ns,
        })
    }
}

/// What a part's init segment is written with. The muxer hands the init over with its first
/// fragment, which may come after the part ended, so this waits in a queue until then.
pub(super) struct PartStart {
    codec: VideoCodec,
    size: OutputSize,
    first_host_time_ns: u64,
}

impl Segment<'_> {
    /// A new frame from the stream, encoded at its own host time.
    pub(super) fn encode_new(&mut self, frame: CapturedFrame) -> Result<(), SegmentError> {
        let host_time_ns = frame.host_time_ns;
        // A repeat already took this spot on the grid, or the frame came too soon after the
        // last. Its picture still goes out with the next repeat.
        if self
            .last_encoded_ns
            .is_some_and(|last| host_time_ns < last + MIN_FRAME_SPACING_NS)
        {
            self.last_frame = Some(frame);
            return Ok(());
        }
        self.encode(&frame, host_time_ns)?;
        self.last_frame = Some(frame);
        Ok(())
    }

    fn encode(&mut self, frame: &CapturedFrame, host_time_ns: u64) -> Result<(), SegmentError> {
        if let Some(last_ns) = self.last_encoded_ns
            && host_time_ns.saturating_sub(last_ns) > FRAME_INTERVAL_NS + TIME_JUMP_LIMIT_NS
        {
            self.end_part_at_jump(last_ns, host_time_ns)?;
        }
        let size = OutputSize {
            width_px: frame.width_px,
            height_px: frame.height_px,
        };
        if self
            .part
            .as_ref()
            .is_some_and(|part| part.encoder.size != size)
        {
            self.finish_part(PART_FINISH_LIMIT)?;
        }
        if self.part.is_none() {
            self.start_part(size, host_time_ns)?;
        }
        let Some(part) = &mut self.part else {
            return Ok(());
        };
        let is_keyframe_forced = part.is_keyframe_wanted || host_time_ns >= part.next_keyframe_ns;
        while part.next_keyframe_ns <= host_time_ns {
            part.next_keyframe_ns += KEYFRAME_INTERVAL_NS;
        }
        if let Err(error) = part.encoder.encode(frame, host_time_ns, is_keyframe_forced) {
            tracing::warn!(exception.message = %error, "video.encode_failed");
            // The frame never reached the encoder, so nothing references it; a keyframe it
            // was to be still has to come.
            part.is_keyframe_wanted = is_keyframe_forced;
            self.counts.dropped += 1;
            return Ok(());
        }
        part.is_keyframe_wanted = false;
        self.counts.encoded += 1;
        self.last_encoded_ns = Some(host_time_ns);
        if !self.is_recording_reported {
            self.is_recording_reported = true;
            let codec = part.encoder.readback.codec;
            let window = self.window_record();
            self.reports.send(&VideoReport::Recording {
                segment: self.request.number,
                window,
                width_px: size.width_px,
                height_px: size.height_px,
                codec,
                first_host_time_ns: host_time_ns,
            })?;
        }
        Ok(())
    }

    /// Starts a part with a new encoder at `size`, and the segment's writer with the first one.
    fn start_part(&mut self, size: OutputSize, host_time_ns: u64) -> Result<(), SegmentError> {
        let sink_channel = self.channels.encoded.clone();
        let sink: EncoderSink = Arc::new(move |output| {
            let _unheard = sink_channel.send(output);
        });
        let encoder =
            Encoder::new(size, sink).map_err(|error| SegmentError::Encoder(error.to_string()))?;
        self.ensure_writer(encoder.readback.codec)?;
        self.part = Some(Part {
            encoder,
            muxer: None,
            next_keyframe_ns: host_time_ns,
            is_keyframe_wanted: false,
            is_awaiting_keyframe: false,
        });
        Ok(())
    }

    /// The loop stood still: the part ends at the last frame and the next frame starts a new
    /// one, so no sample lasts the whole span. An open gap already covers the span.
    fn end_part_at_jump(&mut self, last_ns: u64, host_time_ns: u64) -> Result<(), SegmentError> {
        let start_host_time_ns = last_ns + FRAME_INTERVAL_NS;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a stall is far shorter than the 2^52 ns where f64 loses whole nanoseconds"
        )]
        let length_ms = host_time_ns.saturating_sub(start_host_time_ns) as f64 / 1e6;
        tracing::warn!(video.gap_ms = length_ms, "video.process_stalled");
        self.finish_part(PART_FINISH_LIMIT)?;
        if self.gap.is_none() {
            self.record_gap(VideoGapRecord {
                start_host_time_ns,
                length_ms,
                cause: VideoGapCause::ProcessStalled,
            })?;
        }
        Ok(())
    }

    pub(super) fn drain_encoded(&mut self) -> Result<(), SegmentError> {
        while let Ok(output) = self.channels.encoded_rx.try_recv() {
            if self.part.is_none() {
                continue;
            }
            match output {
                EncoderOutput::Frame(frame) => self.mux(&frame)?,
                EncoderOutput::Dropped { status } => {
                    tracing::warn!(video.status = status, "video.frame_dropped_by_encoder");
                    self.frame_lost();
                }
            }
        }
        Ok(())
    }

    /// A frame lost before the muxer: the next encode is a keyframe, and the frames before it
    /// reference a hole.
    fn frame_lost(&mut self) {
        self.counts.dropped += 1;
        if let Some(part) = &mut self.part {
            part.is_keyframe_wanted = true;
            part.is_awaiting_keyframe = true;
        }
    }

    /// Hands an encoded frame to the part's muxer, which starts at the part's first frame.
    fn mux(&mut self, frame: &EncodedFrame) -> Result<(), SegmentError> {
        let Some(part) = &mut self.part else {
            return Ok(());
        };
        self.counts.output += 1;
        if part.is_awaiting_keyframe {
            if !frame.is_keyframe {
                self.counts.dropped += 1;
                return Ok(());
            }
            part.is_awaiting_keyframe = false;
        }
        if part.muxer.is_none() {
            let start = part.start_muxer(frame, &self.channels.muxed)?;
            self.parts_awaiting_init.push_back(start);
        }
        let Some(muxer) = &mut part.muxer else {
            return Ok(());
        };
        let appended = muxer
            .append(frame)
            .map_err(|error| SegmentError::Encoder(error.to_string()))?;
        match appended {
            MuxerAppend::Appended => {}
            MuxerAppend::Refused => {
                tracing::warn!("video.frame_refused_by_muxer");
                self.frame_lost();
            }
        }
        Ok(())
    }

    pub(super) fn drain_muxed(&mut self) -> Result<(), SegmentError> {
        while let Ok(output) = self.channels.muxed_rx.try_recv() {
            if self.writer.is_none() {
                continue;
            }
            match output {
                MuxerOutput::Init(bytes) => self.start_written_part(&bytes)?,
                MuxerOutput::Fragment {
                    bytes,
                    first_host_time_ns,
                    duration_ms,
                } => self.write_fragment(&bytes, first_host_time_ns, duration_ms)?,
            }
        }
        Ok(())
    }

    /// Starts the oldest part waiting on its init segment in the segment's files.
    fn start_written_part(&mut self, init: &[u8]) -> Result<(), SegmentError> {
        let Some(writer) = &mut self.writer else {
            return Ok(());
        };
        let Some(start) = self.parts_awaiting_init.pop_front() else {
            tracing::warn!("video.init_without_part");
            return Ok(());
        };
        writer
            .start_part(
                init,
                start.codec,
                start.size.width_px,
                start.size.height_px,
                FrameTime::HostTime(start.first_host_time_ns),
            )
            .map_err(SegmentError::Write)?;
        Ok(())
    }

    fn write_fragment(
        &mut self,
        bytes: &[u8],
        first_host_time_ns: Option<u64>,
        duration_ms: f64,
    ) -> Result<(), SegmentError> {
        let Some(writer) = &mut self.writer else {
            return Ok(());
        };
        writer.set_frame_counts(self.counts);
        let written = writer
            .write_fragment(
                bytes,
                first_host_time_ns.map(FrameTime::HostTime),
                duration_ms,
            )
            .map_err(SegmentError::Write)?;
        self.fragments_written += 1;
        tracing::debug!(
            file.name = written.file,
            file.size = written.bytes,
            video.duration_ms = written.duration_ms,
            "video.fragment_written"
        );
        Ok(())
    }

    /// Ends the current part: every frame through the encoder and the muxer, and its last
    /// fragment on disk. The encoder and the muxer share at most `limit` for it.
    pub(super) fn finish_part(&mut self, limit: Duration) -> Result<(), SegmentError> {
        let Some(part) = &self.part else {
            return Ok(());
        };
        let finish_by = Instant::now() + limit;
        // A hung encoder loses its last frames; the muxer still ends the part on what it has.
        if let Err(error) = part.encoder.flush(limit) {
            tracing::warn!(exception.message = %error, "video.encoder_flush_failed");
        }
        self.drain_encoded()?;
        if let Some(part) = self.part.take()
            && let Some(muxer) = part.muxer
        {
            muxer
                .finish(finish_by.saturating_duration_since(Instant::now()))
                .map_err(|error| SegmentError::Encoder(error.to_string()))?;
        }
        self.drain_muxed()?;
        // A muxer that wrote no init leaves its part's start queued; the next part's init must
        // not take it.
        self.parts_awaiting_init.clear();
        Ok(())
    }

    /// Fills the 15 fps grid with the last frame while no new one comes.
    pub(super) fn repeat_last_frame(&mut self) -> Result<(), SegmentError> {
        let Some(last_ns) = self.last_encoded_ns else {
            return Ok(());
        };
        let now_ns = capture::host_now_ns();
        if now_ns < last_ns + REPEAT_AFTER_NS {
            return Ok(());
        }
        let Some(frame) = self.last_frame.take() else {
            return Ok(());
        };
        let mut next_ns = last_ns + FRAME_INTERVAL_NS;
        // The loop stood still, in a slow framework call on this thread or a sleep the app did
        // not stop video for. One repeat just before now goes out, and `encode` ends the part at
        // the jump; filling the span would encode it all at once.
        if now_ns.saturating_sub(next_ns) > TIME_JUMP_LIMIT_NS {
            next_ns = now_ns - FRAME_INTERVAL_NS;
        }
        let mut outcome = Ok(());
        // Up to the frame before now, so a real frame arriving now still fits after them.
        while next_ns + FRAME_INTERVAL_NS <= now_ns {
            outcome = self.encode(&frame, next_ns);
            if outcome.is_err() {
                break;
            }
            self.counts.repeated += 1;
            next_ns += FRAME_INTERVAL_NS;
        }
        self.last_frame = Some(frame);
        outcome
    }
}
