//! The short-call rule, from mc `intake.rs` (`take_in_unless_short`:100). A call this short
//! holds nothing a note could summarise, so it ends with a stored "too short" verdict and no
//! note. Phase 2 has no speech-to-text, so mc's "transcribe the audio instead" branch is absent.

use std::time::Duration;

use lifefs_core::{Platform, Transcript};
use lifefs_settings::Settings;
use lifefs_store::TranscriptVerdict;

/// Fewer caption segments than this gives no note.
pub const MIN_CAPTION_SEGMENTS: usize = 3;

/// The shortest huddle that gets a note: the owner's `slack.min_huddle_seconds`. A huddle often
/// opens by mistake or for a quick question; Meet calls have no length floor, as in mc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MinHuddleLength(Duration);

impl MinHuddleLength {
    pub(crate) fn of(settings: &Settings) -> Self {
        Self(Duration::from_secs(u64::from(
            settings.slack.min_huddle_seconds,
        )))
    }
}

pub(crate) fn judge(
    transcript: &Transcript,
    min_huddle_length: MinHuddleLength,
) -> TranscriptVerdict {
    if transcript.segments.len() < MIN_CAPTION_SEGMENTS {
        return TranscriptVerdict::TooShort;
    }
    let is_huddle = match transcript.platform {
        Platform::Slack => true,
        Platform::Meet | Platform::Teams | Platform::Zoom | Platform::Other => false,
    };
    let length = Duration::try_from(transcript.duration()).unwrap_or(Duration::ZERO);
    if is_huddle && length < min_huddle_length.0 {
        return TranscriptVerdict::TooShort;
    }
    TranscriptVerdict::Kept
}
