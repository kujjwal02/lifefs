//! Silence over 1 s cut out of a window before it goes to a remote provider, which bills by the
//! length of the audio. The voice activity detector's spans decide what is speech. The words in
//! the reply are moved back to the window's own times.
//!
//! meeting-capture cut the finalized stems; lifefs keeps no finalized stem, so the cut runs on
//! the samples of one window.

use crate::{SpeechSpan, Utterance};

/// A pause between two speech spans up to this long stays in the audio sent, so the provider
/// still hears the turn. A longer pause is cut out whole.
pub const MAX_KEPT_SILENCE_MS: u64 = 1_000;

/// The stem rate every provider here takes.
const SAMPLES_PER_MS: u64 = 16;

/// One stretch of the window that stays in the cut audio.
#[derive(Debug, Clone, Copy)]
struct KeptPiece {
    /// Where the piece starts in the cut audio.
    cut_start_ms: u64,
    /// Where it starts in the window.
    window_start_ms: u64,
}

/// A window's speech with its long pauses cut out, and the map back to window times.
#[derive(Debug, Clone)]
pub struct SilenceCut {
    samples: Vec<i16>,
    /// In order, by both starts.
    pieces: Vec<KeptPiece>,
}

impl SilenceCut {
    /// Keeps each span of `spans`, joined with every pause up to `MAX_KEPT_SILENCE_MS` between
    /// them, from the window's `samples`. `spans` are in window milliseconds, in order.
    #[must_use]
    pub fn of(samples: &[i16], spans: &[SpeechSpan]) -> Self {
        let mut cut = Self {
            samples: Vec::new(),
            pieces: Vec::new(),
        };
        for (start_ms, end_ms) in joined_spans(spans) {
            let start = sample_index(start_ms).min(samples.len());
            let end = sample_index(end_ms).clamp(start, samples.len());
            let Some(kept) = samples.get(start..end) else {
                continue;
            };
            cut.pieces.push(KeptPiece {
                cut_start_ms: sample_ms(cut.samples.len()),
                window_start_ms: start_ms,
            });
            cut.samples.extend_from_slice(kept);
        }
        cut
    }

    /// The audio to send.
    #[must_use]
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    /// The utterances of a reply to `samples`, moved to the window's times.
    #[must_use]
    pub fn window_times(&self, utterances: Vec<Utterance>) -> Vec<Utterance> {
        utterances
            .into_iter()
            .map(|mut utterance| {
                utterance.start_s = self.window_seconds(utterance.start_s);
                utterance.end_s = self.window_seconds(utterance.end_s);
                for word in &mut utterance.words {
                    word.start_s = self.window_seconds(word.start_s);
                    word.end_s = self.window_seconds(word.end_s);
                }
                utterance
            })
            .collect()
    }

    /// A time in the cut audio as a time in the window: the offset of the piece it falls in.
    fn window_seconds(&self, cut_s: f64) -> f64 {
        let at_cut_ms = cut_s * 1_000.0;
        let piece = self
            .pieces
            .iter()
            .rev()
            .find(|piece| exact_ms(piece.cut_start_ms) <= at_cut_ms)
            .or_else(|| self.pieces.first());
        piece.map_or(cut_s, |piece| {
            let shift_ms = exact_ms(piece.window_start_ms) - exact_ms(piece.cut_start_ms);
            (at_cut_ms + shift_ms) / 1_000.0
        })
    }
}

/// A millisecond offset as an `f64`. Offsets inside one window fit a `u32`, which converts
/// exactly.
fn exact_ms(ms: u64) -> f64 {
    f64::from(u32::try_from(ms).unwrap_or(u32::MAX))
}

/// `spans` with every pause up to `MAX_KEPT_SILENCE_MS` filled in, as `(start_ms, end_ms)`.
fn joined_spans(spans: &[SpeechSpan]) -> Vec<(u64, u64)> {
    let mut joined: Vec<(u64, u64)> = Vec::new();
    for span in spans {
        match joined.last_mut() {
            Some((_, end_ms)) if span.start_ms <= end_ms.saturating_add(MAX_KEPT_SILENCE_MS) => {
                *end_ms = (*end_ms).max(span.end_ms);
            }
            Some(_) | None => joined.push((span.start_ms, span.end_ms)),
        }
    }
    joined
}

fn sample_index(ms: u64) -> usize {
    usize::try_from(ms.saturating_mul(SAMPLES_PER_MS)).unwrap_or(usize::MAX)
}

fn sample_ms(samples: usize) -> u64 {
    u64::try_from(samples).unwrap_or(u64::MAX) / SAMPLES_PER_MS
}
