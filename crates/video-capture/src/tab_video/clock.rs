//! Places tab fragments on the audio's clock. The audio's UTC comes from one clock reading per
//! audio segment, so a wall clock step with no sleep moves the browser's UTC but not the audio's.
//! Parts keep one browser clock offset until the audio sleeps or changes segment, when its next
//! reading takes in the step too.

use jiff::{SignedDuration, Timestamp};

use super::{AudioPairing, TabFragment};

/// A clock offset step larger than this between parts is logged.
const CLOCK_STEP_LOG_MS: f64 = 1000.0;

/// The browser clock offset the writer places parts by, and the audio it held for.
#[derive(Debug, Clone, Copy)]
struct ClockAnchor {
    offset_ms: f64,
    audio: AudioPairing,
}

/// The anchor parts are placed by. Empty until the first fragment.
#[derive(Debug, Default)]
pub(super) struct TabClock {
    anchor: Option<ClockAnchor>,
}

impl TabClock {
    pub(super) fn is_anchor_new(&self, audio: AudioPairing) -> bool {
        self.anchor
            .as_ref()
            .is_none_or(|anchor| anchor.audio != audio)
    }

    /// The clock step inside a fragment's part, when the fragment would take a new anchor. A
    /// fragment encoded before a sleep can arrive after the wake; its part offset is from before
    /// the sleep, and anchoring on it would place all later video early by the sleep.
    pub(super) fn stale_step_ms(&self, fragment: &TabFragment, audio: AudioPairing) -> Option<f64> {
        let is_anchor_new = self.is_anchor_new(audio);
        let step_ms = fragment.clock_offset_ms? - fragment.part_clock_offset_ms?;
        (is_anchor_new && step_ms.abs() > CLOCK_STEP_LOG_MS).then_some(step_ms)
    }

    /// The fragment's first frame on the anchored offset. A new anchor is taken at the first
    /// fragment and after the audio slept or changed segment.
    pub(super) fn place(
        &mut self,
        fragment: &TabFragment,
        audio: AudioPairing,
        is_part_new: bool,
    ) -> Timestamp {
        let Some(part_offset_ms) = fragment.part_clock_offset_ms else {
            return fragment.first_frame_at;
        };
        let kept = match self.anchor {
            Some(kept) if kept.audio == audio => kept,
            Some(_) | None => {
                if let Some(previous) = self.anchor.as_ref()
                    && (part_offset_ms - previous.offset_ms).abs() > CLOCK_STEP_LOG_MS
                {
                    log_clock_reanchored(fragment, part_offset_ms - previous.offset_ms);
                }
                self.anchor = Some(ClockAnchor {
                    offset_ms: part_offset_ms,
                    audio,
                });
                return fragment.first_frame_at;
            }
        };
        let step_ms = part_offset_ms - kept.offset_ms;
        if is_part_new && step_ms.abs() > CLOCK_STEP_LOG_MS {
            log_clock_step_kept(fragment, step_ms);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a clock step in milliseconds is far inside i64 nanoseconds"
        )]
        let step = SignedDuration::from_nanos((step_ms * 1e6).round() as i64);
        fragment
            .first_frame_at
            .checked_sub(step)
            .unwrap_or(fragment.first_frame_at)
    }
}

// The log calls live apart because each `tracing` macro counts toward `place`'s complexity limit.
fn log_clock_reanchored(fragment: &TabFragment, clock_step_ms: f64) {
    tracing::info!(
        video.capture_id = fragment.capture_id,
        video.part = fragment.part,
        video.clock_step_ms = clock_step_ms,
        "video.tab_clock_reanchored"
    );
}

fn log_clock_step_kept(fragment: &TabFragment, clock_step_ms: f64) {
    tracing::warn!(
        video.capture_id = fragment.capture_id,
        video.part = fragment.part,
        video.clock_step_ms = clock_step_ms,
        video.clock_offset_ms = fragment.clock_offset_ms,
        "video.tab_clock_step_kept"
    );
}
