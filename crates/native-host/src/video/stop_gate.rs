//! The user's Stop for tab video, as the event gate has it for lines: a fragment is refused while
//! a stop request of its session waits, and when its frames meet a Stop-to-Resume stretch, also
//! one that reaches the host after the Resume (decision 104).

use jiff::{SignedDuration, Timestamp};
use lifefs_outbox::{Outbox, OutboxError};

use super::{TabVideoError, VideoFragmentFrame};

/// Whether the user's Stop refuses `frame`.
pub(super) fn is_stopped(outbox: &Outbox, frame: &VideoFragmentFrame) -> Result<bool, OutboxError> {
    if outbox.stop_requested_at(&frame.session_id)?.is_some() {
        return Ok(true);
    }
    // A first frame time that does not read fails the fragment's decode, so it is never written.
    let Ok(first_frame_at) = first_frame_at(frame) else {
        return Ok(false);
    };
    let span = SignedDuration::try_from_secs_f64(frame.duration_ms / 1000.0)
        .unwrap_or(SignedDuration::ZERO);
    let ends_at = first_frame_at.checked_add(span).unwrap_or(first_frame_at);
    outbox.overlaps_stop_stretch(&frame.session_id, (first_frame_at, ends_at))
}

/// The fragment's first frame on the UTC clock. The browser sends fractional milliseconds; the
/// writer keeps microseconds.
pub(super) fn first_frame_at(frame: &VideoFragmentFrame) -> Result<Timestamp, TabVideoError> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a UTC time in microseconds fits i64 for the next 290000 years"
    )]
    let first_frame_us = (frame.first_frame_utc_ms * 1000.0).round() as i64;
    Timestamp::from_microsecond(first_frame_us).map_err(|_| TabVideoError::FirstFrameTime)
}
