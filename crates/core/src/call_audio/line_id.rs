//! The `external_id` parts of each call-audio line, as `CallAudioLine::external_id` joins them.

use jiff::Timestamp;

use super::{CallKey, HeardAs, Stem};
use crate::CaptureEnd;

/// A `TranscriptWindow` line's id. A `not_english` line has its own id, beside the window's
/// `call_language` line, which keeps the id an older build sent.
pub(super) fn window_id(
    call_key: &CallKey,
    stem: Stem,
    window_started_at: Timestamp,
    heard_as: HeardAs,
) -> String {
    let at_ms = window_started_at.as_millisecond();
    match heard_as {
        HeardAs::CallLanguage => format!("{call_key}:transcript_window:{stem}:{at_ms}"),
        HeardAs::NotEnglish => format!("{call_key}:transcript_window:{stem}:{at_ms}:not_english"),
    }
}

pub(super) fn media_id(call_key: &CallKey, kind: &str, at: CaptureEnd) -> String {
    moment_id(call_key, kind, at.timestamp())
}

pub(super) fn moment_id(call_key: &CallKey, kind: &str, at: Timestamp) -> String {
    format!("{call_key}:{kind}:-:{}", at.as_millisecond())
}

pub(super) fn report_id(
    call_key: &CallKey,
    kind: &str,
    at: CaptureEnd,
    reported_at: Timestamp,
) -> String {
    format!(
        "{call_key}:{kind}:-:{}-{}",
        at.timestamp().as_millisecond(),
        reported_at.as_millisecond()
    )
}
