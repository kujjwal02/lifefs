//! The user's Stop for tab video, as the event gate has it for lines: a fragment is refused while
//! a stop request of its session waits, and when its frames meet a Stop-to-Resume stretch, also
//! one that reaches the host after the Resume (decision 104). A pending Stop still takes the
//! capture's tail: the extension flushes its last fragment after the press, so fragments are
//! accepted until the capture reports its end or `STOP_FLUSH_LIMIT` passes, but only when their
//! first frame precedes the press.

use jiff::{SignedDuration, Timestamp};
use lifefs_outbox::{Outbox, OutboxError};

use super::{TabVideoError, VideoFragmentFrame};

/// How long after a Stop press the host still takes fragments. mc-meet sends the last fragment
/// of a stopped capture within this long.
const STOP_FLUSH_LIMIT: SignedDuration = SignedDuration::from_secs(2);

/// Whether the user's Stop refuses `frame`. `is_capture_ended` is true once the session's
/// capture reported `stopped` or `failed`: no fragment follows it.
pub(super) fn is_stopped(
    outbox: &Outbox,
    frame: &VideoFragmentFrame,
    is_capture_ended: bool,
) -> Result<bool, OutboxError> {
    // A first frame time that does not read fails the fragment's decode, so it is never written.
    let Ok(first_frame_at) = first_frame_at(frame) else {
        return Ok(false);
    };
    if let Some(requested_at) = outbox.stop_requested_at(&frame.session_id)? {
        let is_flush_over = Timestamp::now()
            .checked_sub(STOP_FLUSH_LIMIT)
            .is_ok_and(|limit_start| requested_at <= limit_start);
        // The flush keeps the tail recorded before the press; frames after it are content
        // captured after the user's Stop.
        let is_after_press = first_frame_at >= requested_at;
        return Ok(is_capture_ended || is_flush_over || is_after_press);
    }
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
