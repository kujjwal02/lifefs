//! One speaker across the segments of a capture. A capture that restarted has one remote file per
//! segment, and the model numbers the speakers of each file from 0. Two speakers of different
//! segments whose voice vectors are close get one call speaker number, so the server gives the
//! person one name.
//!
//! Hand-written: sherpa-onnx separates one file per call, and its clustering is not exposed for
//! vectors from several files. The cutoff is the one the model's own clustering uses.

use std::path::Path;

use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};

use crate::bounds::normalize;
use crate::{CLUSTER_THRESHOLD, DiarizeError, EmbeddingModelName, Pyannote};

/// One remote stem file of a capture, and where it starts in the call.
#[derive(Debug, Clone, Copy)]
pub struct StemSegment<'path> {
    pub wav_path: &'path Path,
    /// Milliseconds from the capture's first sample to the file's first sample.
    pub offset_ms: u32,
}

/// A speaker of the whole call, as the segments so far heard them.
struct CallSpeaker {
    number: u8,
    /// The sum of the unit vectors matched to this speaker. Empty for a speaker with no vector.
    vector_sum: Vec<f32>,
}

impl Pyannote {
    /// Separates each segment, then joins the speakers of different segments whose voices
    /// match. Turn times count from the capture's first sample. Each call speaker with a voice
    /// gets one unit vector: the mean of its matched vectors.
    ///
    /// # Errors
    ///
    /// What `separate` returns for a segment, or `TooManySpeakers`.
    pub fn separate_segments(
        &self,
        segments: &[StemSegment<'_>],
    ) -> Result<(Vec<SpeakerTurn>, Vec<VoiceEmbedding>), DiarizeError> {
        let mut speakers: Vec<CallSpeaker> = Vec::new();
        let mut call_turns = Vec::new();
        for segment in segments {
            let (turns, voices) = self.separate(segment.wav_path)?;
            let numbers = join_segment(&mut speakers, &turns, &voices)?;
            for turn in turns {
                let speaker = numbers
                    .iter()
                    .find(|(local, _)| *local == turn.speaker)
                    .map(|(_, number)| *number)
                    .ok_or(DiarizeError::InvalidOutput)?;
                call_turns.push(SpeakerTurn {
                    speaker,
                    start_ms: turn.start_ms.saturating_add(segment.offset_ms),
                    end_ms: turn.end_ms.saturating_add(segment.offset_ms),
                });
            }
        }
        Ok((call_turns, call_voices(speakers, self.embedding_model())?))
    }
}

/// The call speaker number of each speaker of one segment, as `(segment number, call number)`.
/// Matches go closest first, and no two speakers of one segment share a call speaker: the model
/// already told them apart.
fn join_segment(
    speakers: &mut Vec<CallSpeaker>,
    turns: &[SpeakerTurn],
    voices: &[VoiceEmbedding],
) -> Result<Vec<(u8, u8)>, DiarizeError> {
    let mut candidates: Vec<(f32, u8, usize)> = Vec::new();
    for voice in voices {
        for (index, speaker) in speakers.iter().enumerate() {
            let distance = cosine_distance(&voice.vector, &speaker.vector_sum);
            if distance < CLUSTER_THRESHOLD {
                candidates.push((distance, voice.speaker, index));
            }
        }
    }
    candidates.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut numbers: Vec<(u8, u8)> = Vec::new();
    let mut taken: Vec<usize> = Vec::new();
    for (_, local, index) in candidates {
        if numbers.iter().any(|(matched, _)| *matched == local) || taken.contains(&index) {
            continue;
        }
        let Some(speaker) = speakers.get_mut(index) else {
            continue;
        };
        if let Some(voice) = voices.iter().find(|voice| voice.speaker == local) {
            add_vector(&mut speaker.vector_sum, &voice.vector);
        }
        numbers.push((local, speaker.number));
        taken.push(index);
    }
    let locals = turns
        .iter()
        .map(|turn| turn.speaker)
        .chain(voices.iter().map(|voice| voice.speaker));
    for local in locals {
        if numbers.iter().any(|(matched, _)| *matched == local) {
            continue;
        }
        let number = u8::try_from(speakers.len()).map_err(|_| DiarizeError::TooManySpeakers)?;
        let vector_sum = voices
            .iter()
            .find(|voice| voice.speaker == local)
            .map(|voice| voice.vector.clone())
            .unwrap_or_default();
        speakers.push(CallSpeaker { number, vector_sum });
        numbers.push((local, number));
    }
    Ok(numbers)
}

/// 1 minus the cosine similarity of a unit vector and a sum of unit vectors. 2 for a speaker
/// with no vector, so it never matches.
fn cosine_distance(unit: &[f32], sum: &[f32]) -> f32 {
    if sum.is_empty() || sum.len() != unit.len() {
        return 2.0;
    }
    // f32 holds a dot product of 512 unit components to about 1e-5, far below the cutoff.
    let dot: f32 = unit.iter().zip(sum).map(|(left, right)| left * right).sum();
    let norm = sum.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm <= f32::EPSILON {
        return 2.0;
    }
    1.0 - dot / norm
}

fn add_vector(sum: &mut [f32], vector: &[f32]) {
    for (total, value) in sum.iter_mut().zip(vector) {
        *total += value;
    }
}

/// One unit vector per call speaker that has a voice.
fn call_voices(
    speakers: Vec<CallSpeaker>,
    embedding_model: &EmbeddingModelName,
) -> Result<Vec<VoiceEmbedding>, DiarizeError> {
    speakers
        .into_iter()
        .filter(|speaker| !speaker.vector_sum.is_empty())
        .map(|mut speaker| {
            normalize(&mut speaker.vector_sum)?;
            Ok(VoiceEmbedding {
                speaker: speaker.number,
                model: embedding_model.as_str().to_owned(),
                vector: speaker.vector_sum,
            })
        })
        .collect()
}
