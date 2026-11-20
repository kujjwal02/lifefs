//! The segment's writer and the records it lists in `video.json`: gaps and window changes.

use std::time::Instant;

use capture_protocol::{
    VideoErrorKind, VideoGapCause, VideoReport, WindowChangeCause, WindowRecord,
};
use video_capture::mac::stream::{OutputSize, STREAM_CALL_LIMIT};
use video_capture::{
    SegmentSource, SegmentStart, VideoCodec, VideoGapRecord, VideoSegmentWriter, WindowChangeRecord,
};

use super::encoding::FRAME_INTERVAL_NS;
use super::stream::{record_of, stop_stream};
use super::{Segment, SegmentError, StopCause};

/// A span with no new frame, open until frames come back.
#[derive(Clone, Copy)]
pub(super) struct OpenGap {
    start_host_time_ns: u64,
    pub(super) cause: VideoGapCause,
}

/// A record for `video.json` that came before the writer, which starts at the first frame.
pub(super) enum PendingNote {
    Gap(VideoGapRecord),
    WindowChange(WindowChangeRecord),
    StreamRebuild,
}

impl Segment<'_> {
    /// Starts the segment's writer at its first frame, so a window that never shows leaves no
    /// segment. What came before it goes in now.
    pub(super) fn ensure_writer(&mut self, codec: VideoCodec) -> Result<(), SegmentError> {
        if self.writer.is_some() {
            return Ok(());
        }
        let writer = VideoSegmentWriter::start(SegmentStart {
            folder: &self.request.folder,
            number: self.request.number,
            audio_segment: self.request.audio_segment,
            call_id: &self.request.call_id,
            platform: self.request.platform,
            codec,
            source: SegmentSource::Window {
                window: self.window_record(),
                clock: capture::utc_anchor(),
            },
        })
        .map_err(SegmentError::Start)?;
        self.writer = Some(writer);
        for note in std::mem::take(&mut self.pending_notes) {
            self.note(note)?;
        }
        Ok(())
    }

    /// Lists a record in `video.json`, or keeps it until the writer starts.
    pub(super) fn note(&mut self, note: PendingNote) -> Result<(), SegmentError> {
        let Some(writer) = &mut self.writer else {
            self.pending_notes.push(note);
            return Ok(());
        };
        let stored = match note {
            PendingNote::Gap(gap) => writer.note_gap(gap),
            PendingNote::WindowChange(change) => writer.note_window_change(change),
            PendingNote::StreamRebuild => writer.note_stream_rebuild(),
        };
        if let Err(error) = stored {
            self.reports
                .error(VideoErrorKind::CheckpointFailed, error.to_string())?;
        }
        Ok(())
    }

    pub(super) fn window_record(&self) -> WindowRecord {
        self.window.as_ref().map_or_else(
            || WindowRecord {
                window_id: self.last_window_id.unwrap_or(self.hint.window_id),
                bundle_id: Some(self.hint.bundle_id.clone()),
                title: self.hint.title.clone(),
                pid: self.hint.pid.unwrap_or(0),
            },
            |window| record_of(&window.listed),
        )
    }

    pub(super) fn open_gap(&mut self, cause: VideoGapCause) {
        let start_host_time_ns = self
            .last_encoded_ns
            .map_or_else(capture::host_now_ns, |last| last + FRAME_INTERVAL_NS);
        self.open_gap_at(cause, start_host_time_ns);
    }

    pub(super) fn open_gap_at(&mut self, cause: VideoGapCause, start_host_time_ns: u64) {
        if self.gap.is_none() {
            tracing::debug!(video.gap_cause = %cause, "video.gap_started");
            self.gap = Some(OpenGap {
                start_host_time_ns,
                cause,
            });
        }
    }

    pub(super) fn end_gap(&mut self) -> Result<(), SegmentError> {
        self.end_gap_at(capture::host_now_ns())
    }

    pub(super) fn end_gap_at(&mut self, end_ns: u64) -> Result<(), SegmentError> {
        let Some(gap) = self.gap.take() else {
            return Ok(());
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "a gap is far shorter than the 2^52 ns where f64 loses whole nanoseconds"
        )]
        let length_ms = end_ns.saturating_sub(gap.start_host_time_ns) as f64 / 1e6;
        self.record_gap(VideoGapRecord {
            start_host_time_ns: gap.start_host_time_ns,
            length_ms,
            cause: gap.cause,
        })
    }

    pub(super) fn record_gap(&mut self, record: VideoGapRecord) -> Result<(), SegmentError> {
        tracing::info!(
            video.gap_cause = %record.cause,
            video.gap_ms = record.length_ms,
            "video.gap_ended"
        );
        self.note(PendingNote::Gap(record))?;
        self.reports.send(&VideoReport::Gap {
            segment: self.request.number,
            start_host_time_ns: record.start_host_time_ns,
            length_ms: record.length_ms,
            cause: record.cause,
        })?;
        Ok(())
    }

    pub(super) fn note_window_change(
        &mut self,
        cause: WindowChangeCause,
        window: Option<WindowRecord>,
        size: Option<OutputSize>,
    ) -> Result<(), SegmentError> {
        tracing::info!(video.window_change = %cause, "video.window_changed");
        self.note(PendingNote::WindowChange(WindowChangeRecord {
            host_time_ns: capture::host_now_ns(),
            cause,
            window: window.clone(),
            content_width_pt: None,
            content_height_pt: None,
        }))?;
        self.reports.send(&VideoReport::WindowChanged {
            segment: self.request.number,
            cause,
            window,
            width_px: size.map(|size| size.width_px),
            height_px: size.map(|size| size.height_px),
        })?;
        Ok(())
    }

    /// Closes the segment, if one started, by `close_by`. `cause` is `None` after an error.
    pub(super) fn close(
        &mut self,
        cause: Option<StopCause>,
        close_by: Instant,
    ) -> Result<(), SegmentError> {
        let remaining = || close_by.saturating_duration_since(Instant::now());
        let stopped = self.window.take().map_or(Ok(()), |window| {
            stop_stream(window.stream, remaining().min(STREAM_CALL_LIMIT))
        });
        // The part and the manifest still close after a stop that timed out; the error then
        // ends the process.
        let ended = self
            .end_gap()
            .and_then(|()| self.finish_part(remaining()))
            .and(stopped);
        let Some(mut writer) = self.writer.take() else {
            if cause.is_some() {
                // No window showed, so no segment exists; the app still hears the stop.
                self.reports.send(&VideoReport::Stopped {
                    segment: self.request.number,
                })?;
            }
            return ended;
        };
        writer.set_frame_counts(self.counts);
        let stopped_by = cause.map_or("error", StopCause::as_str).to_owned();
        let record = writer
            .close(Some(stopped_by), Some(capture::utc_anchor()))
            .map_err(SegmentError::Close)?;
        tracing::info!(
            segment.number = record.number,
            video.frames_captured = self.counts.captured,
            video.frames_encoded = self.counts.encoded,
            video.frames_output = self.counts.output,
            video.frames_repeated = self.counts.repeated,
            video.frames_dropped = self.counts.dropped,
            video.fragment_count = record.fragments.len(),
            video.stream_rebuilds = record.stream_rebuilds,
            "video.segment_stopped"
        );
        if cause.is_some() {
            self.reports.send(&VideoReport::Stopped {
                segment: self.request.number,
            })?;
        }
        ended
    }
}
