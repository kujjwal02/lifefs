//! Following the window's size: the stream resizes once a new size holds.

use std::time::{Duration, Instant};

use capture_protocol::{VideoRebuildCause, WindowChangeCause};
use video_capture::mac::stream::{CapturedFrame, OutputSize};

use super::stream::record_of;
use super::{Segment, SegmentError};

/// A new window size must hold this long before the stream follows it, so a drag makes one part.
const RESIZE_SETTLE: Duration = Duration::from_secs(1);

const MAX_WIDTH_PX: f64 = 1280.0;
const MAX_HEIGHT_PX: f64 = 720.0;
/// The hardware encoders' widest frame.
const MAX_SIDE_PX: f64 = 4096.0;

impl Segment<'_> {
    /// Follows a new window size once it has held for `RESIZE_SETTLE`.
    pub(super) fn follow_settled_size(&mut self, now: Instant) -> Result<(), SegmentError> {
        if let Some((size, since)) = self.pending_size
            && now.duration_since(since) >= RESIZE_SETTLE
        {
            self.pending_size = None;
            self.resize_stream(size)?;
        }
        Ok(())
    }

    /// Asks for the stream size the window's frames call for, once it holds for 1 s.
    pub(super) fn follow_size(&mut self, frame: &CapturedFrame) {
        let Some((width_pt, height_pt)) = frame.content_size_pt else {
            return;
        };
        let Some(current) = self
            .window
            .as_ref()
            .and_then(|window| window.stream.as_ref())
            .map(|stream| stream.size)
        else {
            return;
        };
        let wanted = output_size(width_pt, height_pt);
        if wanted == current {
            self.pending_size = None;
            return;
        }
        match self.pending_size {
            Some((size, _)) if size == wanted => {}
            Some(_) | None => self.pending_size = Some((wanted, Instant::now())),
        }
    }

    fn resize_stream(&mut self, size: OutputSize) -> Result<(), SegmentError> {
        let Some(window) = &mut self.window else {
            return Ok(());
        };
        let Some(stream) = &mut window.stream else {
            return Ok(());
        };
        tracing::info!(
            video.width_px = size.width_px,
            video.height_px = size.height_px,
            "video.stream_resizing"
        );
        if let Err(error) = stream.resize(size) {
            tracing::warn!(exception.message = %error, "video.resize_failed");
            return self.rebuild(VideoRebuildCause::ResizeFailed, None);
        }
        let record = record_of(&window.listed);
        self.note_window_change(WindowChangeCause::Resized, Some(record), Some(size))
    }
}

/// The frame size for a window: its point size, scaled down to fit 1280x720 keeping the
/// aspect, in even pixels, as 4:2:0 needs.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the sides are clamped to 2..=4096 first"
)]
pub(super) fn output_size(width_pt: f64, height_pt: f64) -> OutputSize {
    let width_pt = width_pt.max(2.0);
    let height_pt = height_pt.max(2.0);
    let scale = (MAX_WIDTH_PX / width_pt)
        .min(MAX_HEIGHT_PX / height_pt)
        .min(1.0);
    let even = |side: f64| {
        let side = (side * scale).clamp(2.0, MAX_SIDE_PX);
        ((side / 2.0).round() * 2.0) as u32
    };
    OutputSize {
        width_px: even(width_pt),
        height_px: even(height_pt),
    }
}
