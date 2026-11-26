//! The call-level flag of the window plan: the owner's forced mark (decision 121), then the free
//! caption checks, then the model's stored verdict on the captions.

use lifefs_core::Transcript;

use super::{SpeechReason, checks};
use crate::coherence::{CaptionReading, CaptionVerdict};

/// Whether the owner marked the call for speech-to-text in every window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TranscriptMode {
    /// Captions where the checks keep them, words elsewhere.
    Merge,
    /// The stored words in every window with speech, whatever the captions.
    #[expect(
        dead_code,
        reason = "the transcribe step reads the owner's mark once the store keeps it"
    )]
    ForcedSpeech,
}

/// What the merge knows about the call besides its captions and audio lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallJudgement {
    pub mode: TranscriptMode,
    pub reading: CaptionReading,
}

impl CallJudgement {
    /// The call flag. The owner's mark wins, then a free check, then the model's verdict.
    pub(super) fn flag(self, captions: &Transcript) -> Option<SpeechReason> {
        match self.mode {
            TranscriptMode::ForcedSpeech => return Some(SpeechReason::Forced),
            TranscriptMode::Merge => {}
        }
        checks::first_failed(captions).or(match self.reading {
            CaptionReading::NotJudged | CaptionReading::Judged(CaptionVerdict::Coherent) => None,
            CaptionReading::Judged(CaptionVerdict::Garbled) => Some(SpeechReason::Garbled),
            CaptionReading::Judged(CaptionVerdict::OtherLanguage) => {
                Some(SpeechReason::OtherLanguage)
            }
        })
    }
}
