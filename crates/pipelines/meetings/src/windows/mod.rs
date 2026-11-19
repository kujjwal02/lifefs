//! The merge of captions with speech-to-text, per 5-minute window of the capture. A window
//! keeps its caption lines unless mc's caption checks fail for it (empty, too few, failed,
//! sparse, other script); then the desktop's speech words for that window replace them. The
//! merge is pure: the transcribe step reads the inputs and stores the output.
//!
//! mc's LLM coherence check and its language-check clips are not here: both need the audio,
//! which stays on the desktop.

mod checks;
mod plan;
mod timeline;

use std::collections::BTreeMap;

use lifefs_core::{CallAudioLine, Stem, TRANSCRIPT_WINDOW_MS, TimedWord, Transcript};

/// Why a window takes its lines from speech-to-text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpeechReason {
    /// The call has no caption line.
    Empty,
    /// The call has too few caption lines for a note.
    TooFew,
    /// The call app reported its captions off or unreadable.
    Failed,
    /// The window's captions hold too few words for the speech in it.
    Sparse,
    /// The captions are in another script or language.
    OtherLanguage,
}

/// A stretch of the call, in seconds from the transcript's start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallSpan {
    pub from_s: f64,
    pub to_s: f64,
}

impl CallSpan {
    fn contains(self, call_s: f64) -> bool {
        self.from_s <= call_s && call_s < self.to_s
    }
}

/// One speech word on the transcript's clock.
#[derive(Debug, Clone)]
struct SpokenWord {
    text: String,
    start_s: f64,
    end_s: f64,
}

/// The speech words of one window of the capture, per stem.
struct SpeechWindow {
    span: CallSpan,
    local: Vec<SpokenWord>,
    remote: Vec<SpokenWord>,
}

/// How many of each the merge made or dropped. Counts only, so they may reach logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MergeCounts {
    pub caption_lines: usize,
    pub speech_lines: usize,
    pub echo_words: usize,
    /// Remote speech lines no caption speaker overlaps.
    pub unnamed_lines: usize,
}

/// The caption transcript with the windows that fail the caption checks replaced by the speech
/// in `lines`. With no speech lines, or when every window keeps its captions, the reply is
/// `captions` unchanged.
pub(crate) fn merged_transcript(
    captions: &Transcript,
    lines: &[CallAudioLine],
) -> (Transcript, MergeCounts) {
    let windows = speech_windows(captions, lines);
    let call_flag = checks::first_failed(captions);
    let plans = plan::plan(captions, &windows, call_flag);
    let mut speech_spans = Vec::new();
    let mut speech_lines = Vec::new();
    for (window, plan) in windows.iter().zip(&plans) {
        match plan.speech {
            Some(
                SpeechReason::Empty
                | SpeechReason::TooFew
                | SpeechReason::Failed
                | SpeechReason::Sparse
                | SpeechReason::OtherLanguage,
            ) => {
                speech_spans.push(plan.span);
                speech_lines.extend(timeline::speech_lines(Stem::Local, &window.local));
                speech_lines.extend(timeline::speech_lines(Stem::Remote, &window.remote));
            }
            None => {}
        }
    }
    if speech_spans.is_empty() {
        let counts = MergeCounts {
            caption_lines: captions.segments.len(),
            speech_lines: 0,
            echo_words: 0,
            unnamed_lines: 0,
        };
        return (captions.clone(), counts);
    }
    timeline::merged(captions, &speech_spans, speech_lines)
}

/// The transcript windows in `lines`, by window number, with word times moved from each
/// window's own start to the transcript's clock.
fn speech_windows(captions: &Transcript, lines: &[CallAudioLine]) -> Vec<SpeechWindow> {
    let window_s = f64::from(TRANSCRIPT_WINDOW_MS) / 1000.0;
    let mut by_number: BTreeMap<u32, SpeechWindow> = BTreeMap::new();
    for line in lines {
        match line {
            CallAudioLine::TranscriptWindow {
                stem,
                window,
                window_started_at,
                words,
                ..
            } => {
                let from_s = window_started_at
                    .duration_since(captions.started_at)
                    .as_secs_f64();
                let entry = by_number.entry(*window).or_insert_with(|| SpeechWindow {
                    span: CallSpan {
                        from_s,
                        to_s: from_s + window_s,
                    },
                    local: Vec::new(),
                    remote: Vec::new(),
                });
                // The two stems of a window start within a few samples of each other.
                entry.span.from_s = entry.span.from_s.min(from_s);
                entry.span.to_s = entry.span.to_s.max(from_s + window_s);
                let spoken = words.iter().map(|word| on_call_clock(word, from_s));
                match stem {
                    Stem::Local => entry.local.extend(spoken),
                    Stem::Remote => entry.remote.extend(spoken),
                }
            }
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptsComplete { .. } => {}
        }
    }
    let mut windows: Vec<SpeechWindow> = by_number.into_values().collect();
    for window in &mut windows {
        window
            .local
            .sort_by(|first, second| first.start_s.total_cmp(&second.start_s));
        window
            .remote
            .sort_by(|first, second| first.start_s.total_cmp(&second.start_s));
    }
    windows
}

fn on_call_clock(word: &TimedWord, window_from_s: f64) -> SpokenWord {
    SpokenWord {
        text: word.text.clone(),
        start_s: window_from_s + f64::from(word.start_ms) / 1000.0,
        end_s: window_from_s + f64::from(word.end_ms) / 1000.0,
    }
}
