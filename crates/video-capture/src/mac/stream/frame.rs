//! Reads a `ScreenCaptureKit` sample buffer: its frame status, its picture, and its host time.
//!
//! Unsafe code: `CapturedFrame` moves a sample buffer to the encoder's thread.

use cidre::{arc, cf, cg, cm, sc};

use super::StreamEvent;

/// One complete frame. The sample buffer is retained until the encoder takes it.
pub struct CapturedFrame {
    sample: arc::R<cm::SampleBuf>,
    /// Host time of the frame, on the same clock as the audio stems.
    pub host_time_ns: u64,
    pub width_px: u32,
    pub height_px: u32,
    /// The window's size in display pixels, from the frame's content rect, content scale and
    /// display scale.
    pub content_size_px: Option<(f64, f64)>,
}

// SAFETY: a CMSampleBuffer is safe to retain and read from any thread, and its pixel buffer is
// not written after ScreenCaptureKit hands it over.
unsafe impl Send for CapturedFrame {}

impl CapturedFrame {
    pub(crate) fn image(&self) -> Option<&cidre::cv::ImageBuf> {
        self.sample.image_buf()
    }
}

/// The frame's status and, for a complete frame, the frame itself.
pub(super) fn read_frame(sample_buf: &cm::SampleBuf) -> StreamEvent {
    let info = sample_buf
        .attaches(false)
        .and_then(|attachments| attachments.iter().next());
    let status = info
        .and_then(|info| info.get(sc::FrameInfo::status().as_cf()))
        .and_then(cf::Plist::try_as_number)
        .and_then(cf::Number::to_i64);
    // The frame status values, in SCFrameStatus order.
    match status {
        Some(0) => {}
        Some(2 | 3) => return StreamEvent::Hidden,
        // Idle, started and stopped frames carry no picture; a missing status is unreadable.
        Some(_) | None => return StreamEvent::Idle,
    }
    let Some(image) = sample_buf.image_buf() else {
        return StreamEvent::Idle;
    };
    let size = image.encoded_size();
    let content_rect = info
        .and_then(|info| info.get(sc::FrameInfo::content_rect().as_cf()))
        .and_then(cf::Plist::try_as_raw_dictionary)
        .and_then(cg::Rect::from_dictionary_representation);
    let content_scale = info
        .and_then(|info| info.get(sc::FrameInfo::content_scale().as_cf()))
        .and_then(cf::Plist::try_as_number)
        .and_then(cf::Number::to_f64)
        .filter(|scale| *scale > 0.0);
    let pixels_per_point = info
        .and_then(|info| info.get(sc::FrameInfo::scale_factor().as_cf()))
        .and_then(cf::Plist::try_as_number)
        .and_then(cf::Number::to_f64)
        .filter(|scale| *scale > 0.0);
    // The content rect is in points of the output, scaled by the content scale to fit it; the
    // display scale turns the window's points into its pixels (OBS reads the same three keys).
    let content_size_px = content_rect.zip(content_scale).zip(pixels_per_point).map(
        |((rect, scale), pixels_per_point)| {
            (
                rect.size.width / scale * pixels_per_point,
                rect.size.height / scale * pixels_per_point,
            )
        },
    );
    StreamEvent::Frame(CapturedFrame {
        sample: sample_buf.retained(),
        host_time_ns: host_time_ns(sample_buf.pts()),
        width_px: whole_px(size.width),
        height_px: whole_px(size.height),
        content_size_px,
    })
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "frame sizes are small positive numbers"
)]
fn whole_px(size: f64) -> u32 {
    size.max(0.0).round() as u32
}

/// A host-clock `CMTime` in nanoseconds.
pub(crate) fn host_time_ns(time: cm::Time) -> u64 {
    if time.scale <= 0 {
        return 0;
    }
    let nanos = i128::from(time.value) * 1_000_000_000 / i128::from(time.scale);
    u64::try_from(nanos).unwrap_or(0)
}

/// A host time in nanoseconds as a `CMTime` on the host clock's nanosecond scale.
pub(crate) fn host_cm_time(host_time_ns: u64) -> cm::Time {
    cm::Time::new(
        i64::try_from(host_time_ns).unwrap_or(i64::MAX),
        1_000_000_000,
    )
}
