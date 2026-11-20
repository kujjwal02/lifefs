//! The rule that picks a call's naming line among its diarization lines.

use jiff::Timestamp;
use lifefs_core::CallAudioLine;

use super::CallAudioInput;

/// The line that numbers a call's speakers, of `lines` newest first: of the lines that still
/// hold a voice vector, the newest of the earliest capture; else the newest line. The owner's
/// confirmations sit on its numbers, so a rejoin's later capture never takes it over: its
/// speakers map onto these numbers by voice. A forget, or the strip of decision 89, can leave a
/// line with no vector; its numbers name nobody the owner confirmed, and no forget could find a
/// voice by them. The speaker rows, the labels and the forget's reference all read this line.
#[must_use]
pub fn naming_line(lines: &[CallAudioInput]) -> Option<&CallAudioInput> {
    naming_position(
        lines
            .iter()
            .map(|input| (&input.line, input.capture_started_at)),
    )
    .and_then(|index| lines.get(index))
}

/// The position in `lines`, newest first, each with the start of the capture that holds it, of
/// the line [`naming_line`] picks.
pub(crate) fn naming_position<'line>(
    lines: impl IntoIterator<Item = (&'line CallAudioLine, Option<Timestamp>)>,
) -> Option<usize> {
    let holds_vector = |line: &CallAudioLine| match line {
        CallAudioLine::Diarization { voices, .. } => !voices.is_empty(),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. } => false,
    };
    // A line no closed capture holds sorts after every capture.
    let capture_order = |started_at: Option<Timestamp>| (started_at.is_none(), started_at);
    let mut line_count = 0;
    let mut best: Option<(usize, Option<Timestamp>)> = None;
    for (index, (line, capture_started_at)) in lines.into_iter().enumerate() {
        line_count = index + 1;
        if !holds_vector(line) {
            continue;
        }
        // Only an earlier capture replaces the best, so the newest line of a capture stays.
        match best {
            Some((_, best_capture))
                if capture_order(best_capture) <= capture_order(capture_started_at) => {}
            Some(_) | None => best = Some((index, capture_started_at)),
        }
    }
    best.map(|(index, _)| index)
        .or_else(|| (line_count > 0).then_some(0))
}
