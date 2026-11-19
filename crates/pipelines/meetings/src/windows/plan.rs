//! Which 5-minute windows of the call take their lines from speech-to-text. A window whose
//! captions are sparse or in another language does. A call-level flag sends every window except
//! those with dense captions. From mc `transcribe/windows.rs`; mc measured speech with a voice
//! detector over the audio, and the server has only the speech words, so the time they cover
//! stands in for it.

use lifefs_core::Transcript;

use super::checks;
use super::{CallSpan, SpeechReason, SpeechWindow, SpokenWord};

/// Fewer caption words than this per minute of speech means the captions dropped speech.
/// Calls with working captions measured 42 to 216.
const MIN_CAPTION_WORDS_PER_VOICED_MIN: f64 = 30.0;
/// A window over this many caption words per minute of speech keeps its captions under a
/// call-level flag.
const MIN_TRUSTED_WORDS_PER_VOICED_MIN: f64 = 100.0;
/// A window with less speech than this has nothing worth replacing its captions.
const MIN_VOICED_MIN: f64 = 0.1;
/// Words closer than this belong to one stretch of speech. The desktop transcribes the whole
/// window, silences included, so a longer gap between words is silence and not speech.
const MAX_PAUSE_IN_SPEECH_S: f64 = 1.0;

/// One window and what the checks decided for it.
pub(super) struct WindowPlan {
    pub span: CallSpan,
    /// Why the window takes speech-to-text lines, or `None` when its captions stay.
    pub speech: Option<SpeechReason>,
}

/// Every window that has speech words, decided with `call_flag`.
pub(super) fn plan(
    captions: &Transcript,
    windows: &[SpeechWindow],
    call_flag: Option<SpeechReason>,
) -> Vec<WindowPlan> {
    windows
        .iter()
        .map(|window| {
            let lines: Vec<&str> = captions
                .segments
                .iter()
                // By the middle, as the transcript keeps or drops a line.
                .filter(|segment| {
                    window
                        .span
                        .contains(f64::midpoint(segment.start_s, segment.end_s))
                })
                .map(|segment| segment.text.as_str())
                .filter(|text| checks::is_speech(text))
                .collect();
            let caption_words: usize = lines
                .iter()
                .map(|line| line.split_whitespace().count())
                .sum();
            let voiced_min = voiced_minutes(window);
            WindowPlan {
                span: window.span,
                speech: decide(caption_words, voiced_min, &lines, call_flag),
            }
        })
        .collect()
}

fn decide(
    caption_words: usize,
    voiced_min: f64,
    lines: &[&str],
    call_flag: Option<SpeechReason>,
) -> Option<SpeechReason> {
    if voiced_min < MIN_VOICED_MIN {
        return None;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "word counts stay far below 2^52"
    )]
    let words_per_min = caption_words as f64 / voiced_min;
    match call_flag {
        // No captions to keep.
        Some(flag @ (SpeechReason::Empty | SpeechReason::TooFew)) => return Some(flag),
        Some(SpeechReason::Failed | SpeechReason::Sparse | SpeechReason::OtherLanguage) | None => {}
    }
    if words_per_min < MIN_CAPTION_WORDS_PER_VOICED_MIN {
        return Some(SpeechReason::Sparse);
    }
    if checks::is_other_language(lines) {
        return Some(SpeechReason::OtherLanguage);
    }
    let flag = call_flag?;
    let is_trusted = words_per_min > MIN_TRUSTED_WORDS_PER_VOICED_MIN;
    (!is_trusted).then_some(flag)
}

/// The minutes the window's words cover on either stem, with short pauses counted as speech.
fn voiced_minutes(window: &SpeechWindow) -> f64 {
    let mut words: Vec<&SpokenWord> = window.local.iter().chain(&window.remote).collect();
    words.sort_by(|first, second| first.start_s.total_cmp(&second.start_s));
    let mut voiced_s = 0.0;
    let mut stretch: Option<(f64, f64)> = None;
    for word in words {
        stretch = match stretch {
            Some((from_s, to_s)) if word.start_s - to_s <= MAX_PAUSE_IN_SPEECH_S => {
                Some((from_s, to_s.max(word.end_s)))
            }
            Some((from_s, to_s)) => {
                voiced_s += to_s - from_s;
                Some((word.start_s, word.end_s))
            }
            None => Some((word.start_s, word.end_s)),
        };
    }
    if let Some((from_s, to_s)) = stretch {
        voiced_s += to_s - from_s;
    }
    voiced_s / 60.0
}
