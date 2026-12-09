//! Writing, closing and decoding one session's tab video fragments, and logging the ones lost.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use video_capture::{AudioPairing, TabFragment, TabFragmentOutcome, TabSegmentEnd, TabVideoWriter};

use super::{SessionVideo, TabVideoError, VideoFragmentFrame, stop_gate};

pub(super) fn write_logged(
    writer: &mut TabVideoWriter,
    audio: AudioPairing,
    fragment: &TabFragment,
) {
    match writer.write(fragment, audio) {
        Ok(TabFragmentOutcome::Written { .. }) => {}
        // A repeat, a fragment of an ended capture or one from before the audio started.
        Ok(
            TabFragmentOutcome::Repeat
            | TabFragmentOutcome::FromEndedCapture
            | TabFragmentOutcome::StaleClock { .. }
            | TabFragmentOutcome::BeforeSegment,
        ) => tracing::debug!("the writer skipped a tab video fragment"),
        Err(error) => log_lost_fragment(&TabVideoError::Writer(error)),
    }
}

pub(super) fn log_lost_fragment(error: &TabVideoError) {
    tracing::warn!(
        error.kind = "native_host.tab_video_fragment_lost",
        exception.message = %error,
        "a tab video fragment was not written"
    );
}

pub(super) fn close(session: SessionVideo) {
    let mut writer = match session {
        SessionVideo::Writing { writer, .. } => writer,
        SessionVideo::AwaitingFolder { held, .. } => {
            // The capture ended before the folder or its audio was ready, so these have no home.
            if !held.is_empty() {
                log_lost_fragment(&TabVideoError::EndedWaiting);
            }
            return;
        }
    };
    if let Err(error) = writer.close_segment(TabSegmentEnd::Stopped) {
        tracing::warn!(
            error.kind = "native_host.tab_video_close_failed",
            exception.message = %error,
            "a tab video segment did not close; launch repair ends it"
        );
    }
}

/// A fragment lasts zero or more milliseconds.
pub(super) fn check_duration(frame: &VideoFragmentFrame) -> Result<(), TabVideoError> {
    if frame.duration_ms.is_finite() && frame.duration_ms >= 0.0 {
        Ok(())
    } else {
        Err(TabVideoError::Duration)
    }
}

pub(super) fn decode(frame: &VideoFragmentFrame) -> Result<TabFragment, TabVideoError> {
    check_duration(frame)?;
    let first_frame_at = stop_gate::first_frame_at(frame)?;
    Ok(TabFragment {
        capture_id: frame.capture_id.clone(),
        part: frame.part,
        codec: frame.codec.video_codec(),
        width_px: frame.width_px,
        height_px: frame.height_px,
        init_segment: STANDARD.decode(&frame.init_base64)?,
        index: frame.index,
        first_frame_at,
        part_clock_offset_ms: frame.part_clock_offset_ms,
        clock_offset_ms: frame.clock_offset_ms,
        duration_ms: frame.duration_ms,
        frame_count: frame.frame_count,
        playback_latency_ms: frame.playback_latency_ms,
        playback_base_latency_ms: frame.playback_base_latency_ms,
        bytes: STANDARD.decode(&frame.bytes_base64)?,
    })
}
