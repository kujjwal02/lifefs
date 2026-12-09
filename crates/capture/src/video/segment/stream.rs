//! The window stream: its callbacks, starts, stops, rebuilds and resizes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use capture::{PermissionService, PermissionState};
use capture_protocol::{
    VideoGapCause, VideoRebuildCause, VideoReport, WindowChangeCause, WindowRecord,
};
use video_capture::ListedWindow;
use video_capture::mac::stream::{
    OutputSize, STREAM_CALL_LIMIT, SharedWindow, StreamError, StreamEvent, StreamSink, StreamStop,
    WindowStream,
};

use super::lookup::{LOOKUP_INTERVAL, LookupPurpose};
use super::output::PendingNote;
use super::resize::output_size;
use super::{
    FrameStatus, REBUILD_LIMIT, STALL_LIMIT, Segment, SegmentError, SegmentStop, StopCause,
};
use crate::video::screen_recording_state;

/// Frames flowing this long after a rebuild end the episode, so the count starts again.
const REBUILD_EPISODE_RESET: Duration = Duration::from_secs(30);

/// The window the segment records.
pub(super) struct RecordedWindow {
    pub(super) listed: ListedWindow,
    pub(super) stream: Option<WindowStream>,
    pub(super) stream_generation: u64,
}

impl Segment<'_> {
    /// Starts the rebuild count again once the stream works for a while after a rebuild.
    pub(super) fn end_rebuild_episode(&mut self, now: Instant) {
        if self.rebuilds_in_episode > 0
            && self
                .last_rebuild
                .is_some_and(|at| now.duration_since(at) >= REBUILD_EPISODE_RESET)
            && self.is_stream_healthy(now)
        {
            tracing::info!(
                video.rebuilds = self.rebuilds_in_episode,
                "video.rebuild_episode_ended"
            );
            self.rebuilds_in_episode = 0;
        }
    }

    /// Handles one stream callback. `Some` ends the segment.
    pub(super) fn stream_event(
        &mut self,
        generation: u64,
        event: StreamEvent,
    ) -> Result<Option<SegmentStop>, SegmentError> {
        let Some(window) = &self.window else {
            return Ok(None);
        };
        if window.stream.is_none() || window.stream_generation != generation {
            return Ok(None);
        }
        match event {
            StreamEvent::Frame(frame) => {
                self.last_callback = Instant::now();
                self.last_status = FrameStatus::Complete;
                self.last_captured_ns = Some(frame.host_time_ns);
                self.counts.captured += 1;
                self.end_gap()?;
                self.follow_size(&frame);
                self.encode_new(frame)?;
            }
            StreamEvent::Idle => {
                self.last_callback = Instant::now();
                self.last_status = FrameStatus::Idle;
                self.counts.idle += 1;
                self.end_gap()?;
            }
            StreamEvent::Hidden => {
                self.last_callback = Instant::now();
                self.last_status = FrameStatus::Hidden;
                self.open_gap(VideoGapCause::WindowHidden);
            }
            StreamEvent::Stopped(stop) => {
                tracing::warn!(video.stream_stop = %stop, "video.stream_stopped");
                match stop {
                    StreamStop::ByUser => {
                        return Ok(Some(SegmentStop::new(StopCause::User, Instant::now())));
                    }
                    StreamStop::NoSource => self.window_closed()?,
                    StreamStop::BySystem | StreamStop::Other { .. } => {
                        // The stream is already stopped, so dropping it is enough.
                        if let Some(window) = &mut self.window {
                            window.stream = None;
                        }
                        self.rebuild(VideoRebuildCause::StreamStopped, None)?;
                    }
                }
            }
        }
        Ok(None)
    }

    /// Whether the stream works since its last rebuild: complete frames lately, or an idle
    /// status, which a still window sends once and then nothing.
    fn is_stream_healthy(&self, now: Instant) -> bool {
        match self.last_status {
            FrameStatus::Complete => now.duration_since(self.last_callback) < STALL_LIMIT,
            FrameStatus::Idle => self
                .last_rebuild
                .is_some_and(|rebuilt| self.last_callback >= rebuilt),
            FrameStatus::NotYet | FrameStatus::Hidden => false,
        }
    }

    pub(super) fn window_closed(&mut self) -> Result<(), SegmentError> {
        if let Some(window) = self.window.take() {
            self.last_window_id = Some(window.listed.window_id);
            stop_stream(window.stream, STREAM_CALL_LIMIT)?;
        }
        self.open_gap(VideoGapCause::WindowMissing);
        self.lookup.due = Some((Instant::now(), LookupPurpose::Find));
        self.note_window_change(WindowChangeCause::Closed, None, None)
    }

    /// Counts a rebuild and asks for a fresh window to build the stream on. A stall's gap
    /// starts at `gap_start_ns`, its last new frame; any other at the next grid slot.
    pub(super) fn rebuild(
        &mut self,
        cause: VideoRebuildCause,
        gap_start_ns: Option<u64>,
    ) -> Result<(), SegmentError> {
        self.reports.send(&VideoReport::StreamLost {
            segment: self.request.number,
            cause,
        })?;
        self.rebuilds_in_episode += 1;
        self.last_rebuild = Some(Instant::now());
        tracing::warn!(
            video.rebuilds = self.rebuilds_in_episode,
            "video.stream_rebuild"
        );
        if self.rebuilds_in_episode > REBUILD_LIMIT {
            return Err(SegmentError::RebuildLimit {
                count: self.rebuilds_in_episode,
            });
        }
        // The close stops the stream within its own budget.
        if !self.stop_count.is_stop_read()
            && let Some(window) = &mut self.window
        {
            stop_stream(window.stream.take(), STREAM_CALL_LIMIT)?;
        }
        // A stall check in flight would answer for the stream just dropped, and count a second
        // rebuild for the same fault.
        self.lookup.in_flight = None;
        self.note(PendingNote::StreamRebuild)?;
        match (self.gap.map(|gap| gap.cause), gap_start_ns) {
            // The app learns the stream is back only from a `stream_restart` gap, so an open gap
            // of another cause, such as a hidden window, ends here and the restart gap follows.
            (
                Some(
                    VideoGapCause::WindowHidden
                    | VideoGapCause::WindowMissing
                    | VideoGapCause::ProcessStalled,
                ),
                _,
            ) => {
                let now_ns = capture::host_now_ns();
                self.end_gap_at(now_ns)?;
                self.open_gap_at(VideoGapCause::StreamRestart, now_ns);
            }
            (Some(VideoGapCause::StreamRestart) | None, Some(start_ns)) => {
                self.open_gap_at(VideoGapCause::StreamRestart, start_ns);
            }
            (Some(VideoGapCause::StreamRestart) | None, None) => {
                self.open_gap(VideoGapCause::StreamRestart);
            }
        }
        // Spread the rebuilds, so a stream that fails at once does not use all four in a second.
        self.lookup.due = Some((
            Instant::now() + LOOKUP_INTERVAL * (self.rebuilds_in_episode - 1),
            LookupPurpose::Rebuild,
        ));
        Ok(())
    }

    pub(super) fn start_stream(
        &mut self,
        window: &SharedWindow,
        listed: ListedWindow,
    ) -> Result<Option<SegmentStop>, SegmentError> {
        // A start now would only be stopped again by the close, and spend its budget.
        if self.stop_count.is_stop_read() {
            return Ok(None);
        }
        if let Some(stop) = self.check_screen_recording()? {
            return Ok(Some(stop));
        }
        let was_missing = self.window.is_none();
        let previous_id = self
            .window
            .as_ref()
            .map(|window| window.listed.window_id)
            .or(self.last_window_id);
        if let Some(old) = self.window.take() {
            stop_stream(old.stream, STREAM_CALL_LIMIT)?;
        }
        if self.stop_count.is_stop_read() {
            return Ok(None);
        }
        let pixels_per_point = window.pixels_per_point();
        let size = output_size(
            listed.width_pt * pixels_per_point,
            listed.height_pt * pixels_per_point,
        );
        let (generation, started) = self.open_stream(window, &listed, size);
        let record = record_of(&listed);
        self.window = Some(RecordedWindow {
            listed,
            stream: None,
            stream_generation: generation,
        });
        self.last_window_id = Some(record.window_id);
        self.last_callback = Instant::now();
        self.last_status = FrameStatus::NotYet;
        match started {
            Ok(stream) => {
                if let Some(window) = &mut self.window {
                    window.stream = Some(stream);
                }
            }
            Err(error) if error.is_user_stop() => {
                return Ok(Some(SegmentStop::new(StopCause::User, Instant::now())));
            }
            Err(error) => {
                tracing::warn!(exception.message = %error, "video.stream_start_failed");
                self.rebuild(VideoRebuildCause::StartFailed, None)?;
                return Ok(None);
            }
        }
        self.note_window_streamed(previous_id, was_missing, record, size)?;
        Ok(None)
    }

    /// Starts a stream on the window under a new generation, so the old stream's late
    /// callbacks are told apart.
    fn open_stream(
        &mut self,
        window: &SharedWindow,
        listed: &ListedWindow,
        size: OutputSize,
    ) -> (u64, Result<WindowStream, StreamError>) {
        self.next_stream_generation += 1;
        let generation = self.next_stream_generation;
        let channel = self.channels.stream.clone();
        let sink: StreamSink = Arc::new(move |event| {
            #[cfg(debug_assertions)]
            let Some(event) = crate::inject::pass_video_event(event) else {
                return;
            };
            let _unheard = channel.send((generation, event));
        });
        tracing::info!(
            video.window_id = listed.window_id,
            video.is_on_screen = listed.is_on_screen,
            video.width_px = size.width_px,
            video.height_px = size.height_px,
            "video.stream_starting"
        );
        (generation, WindowStream::start(window, size, &sink))
    }

    /// Ends the segment when Screen Recording is refused. Every stream start checks, not only
    /// the segment's: macOS 15 and later expire the grant monthly, and a refused stream would
    /// only fail into rebuilds and a restart.
    fn check_screen_recording(&self) -> Result<Option<SegmentStop>, SegmentError> {
        let state = screen_recording_state();
        if state != PermissionState::Granted {
            self.reports.send(&VideoReport::Permission {
                service: PermissionService::ScreenRecording,
                state,
            })?;
            return Ok(Some(SegmentStop::new(
                StopCause::ScreenRecordingRefused,
                Instant::now(),
            )));
        }
        Ok(None)
    }

    /// Lists a window change when the stream now records a window that returned or replaced
    /// the last one. The segment's first window is no change.
    fn note_window_streamed(
        &mut self,
        previous_id: Option<u32>,
        was_missing: bool,
        record: WindowRecord,
        size: OutputSize,
    ) -> Result<(), SegmentError> {
        let is_other_window = previous_id.is_some_and(|previous| previous != record.window_id);
        if was_missing || is_other_window {
            let cause = match previous_id {
                None => return Ok(()),
                Some(previous) if previous == record.window_id => WindowChangeCause::Returned,
                Some(_) => WindowChangeCause::Replaced,
            };
            self.note_window_change(cause, Some(record), Some(size))?;
        }
        Ok(())
    }
}

/// Stops a stream, waiting at most `limit`. A stop that fails leaves nothing to do.
///
/// # Errors
///
/// Fails when the stop times out: the capture may still run, and only the process's exit ends
/// it for sure.
pub(super) fn stop_stream(
    stream: Option<WindowStream>,
    limit: Duration,
) -> Result<(), SegmentError> {
    let Some(stream) = stream else {
        return Ok(());
    };
    stream.stop(limit).or_else(|error| stop_failed(&error))
}

/// A stop that timed out fails the segment; any other failed stop leaves nothing running.
fn stop_failed(error: &StreamError) -> Result<(), SegmentError> {
    if error.is_timed_out() {
        return Err(stop_timed_out(error));
    }
    tracing::warn!(exception.message = %error, "video.stream_stop_failed");
    Ok(())
}

fn stop_timed_out(error: &StreamError) -> SegmentError {
    tracing::error!(exception.message = %error, "video.stream_stop_timed_out");
    SegmentError::StreamStopTimedOut(error.to_string())
}

pub(super) fn record_of(listed: &ListedWindow) -> WindowRecord {
    WindowRecord {
        window_id: listed.window_id,
        bundle_id: listed.bundle_id.clone(),
        title: listed.title.clone(),
        pid: listed.pid,
    }
}
