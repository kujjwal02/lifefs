//! One call folder's job: every window of every stem through Parakeet, a window Parakeet leaves
//! empty through Deepgram, each window one line in the outbox, then one closing line.
//!
//! A killed run starts over from the first window. Saved replies answer the windows it already
//! did, and the outbox keeps one row per line id, so no line is written twice.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, SourceKind, SttProvider, TimedWord};
use lifefs_outbox::{Outbox, PendingUpload};
use lifefs_stt::{SpeechToText, StemVoices, Utterance};

use crate::engines::SpeechEngines;
use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::replies::{samples_sha256, save_reply, saved_reply};
use crate::stems::{StemWindow, call_windows, voiced_seconds};

/// Less speech than this is not worth a request to Deepgram.
const MIN_REQUEST_S: f64 = 0.5;

/// Runs the job to its end and returns how many window lines the call has.
///
/// # Errors
///
/// Returns the first error. `Speech` carries the provider's failure class, which decides
/// whether the job is tried again.
pub fn run_call_media(
    job: &ClaimedJob,
    engines: &SpeechEngines,
    outbox: &Outbox,
) -> Result<usize, DesktopJobError> {
    let windows = call_windows(&job.folder)?;
    for window in &windows {
        let line = window_line(job, engines, window)?;
        enqueue_line(outbox, &line, window.window_started_at)?;
    }
    let now = Timestamp::now();
    let complete = CallAudioLine::TranscriptsComplete {
        call_key: job.call_key.clone(),
        at: now,
    };
    enqueue_line(outbox, &complete, now)?;
    Ok(windows.len())
}

fn window_line(
    job: &ClaimedJob,
    engines: &SpeechEngines,
    window: &StemWindow,
) -> Result<CallAudioLine, DesktopJobError> {
    let samples = lifefs_stt::ogg_opus::read_stem_samples(
        &window.wav_path,
        window.start_sample,
        window.sample_count,
    )?;
    let voices = voices_of(window.stem);
    let parakeet_words = heard_words(&engines.parakeet, &job.folder, window, "parakeet", &samples, voices)?;
    let (provider, words) = if parakeet_words.is_empty() && voiced_seconds(&samples) >= MIN_REQUEST_S
    {
        let deepgram_words =
            heard_words(&engines.deepgram, &job.folder, window, "deepgram", &samples, voices)?;
        (SttProvider::Deepgram, deepgram_words)
    } else {
        (SttProvider::Parakeet, parakeet_words)
    };
    Ok(CallAudioLine::TranscriptWindow {
        call_key: job.call_key.clone(),
        stem: line_stem(window.stem),
        window: window.window,
        window_started_at: window.window_started_at,
        provider,
        words,
    })
}

/// The words `engine` hears in `samples`, from a saved reply when one answers the same request.
fn heard_words(
    engine: &impl SpeechToText,
    folder: &Path,
    window: &StemWindow,
    engine_name: &str,
    samples: &[i16],
    voices: StemVoices,
) -> Result<Vec<TimedWord>, DesktopJobError> {
    let file_name = format!("w{:03}-{}-{engine_name}.json", window.window, window.stem);
    let request_key = engine.request_key(voices);
    let samples_hash = samples_sha256(samples);
    let kind = engine.kind();
    if let Some(reply) = saved_reply(folder, &file_name, &request_key, &samples_hash)
        && let Ok(utterances) = kind.utterances(&reply)
    {
        return Ok(timed_words(&utterances));
    }
    let audio = engine.encode(samples)?;
    let reply = engine.transcribe(&audio, voices)?;
    // A reply saved unread would pass for a cache hit and fail every later run.
    let utterances = kind.utterances(&reply)?;
    save_reply(folder, &file_name, &request_key, &samples_hash, &reply)?;
    Ok(timed_words(&utterances))
}

fn timed_words(utterances: &[Utterance]) -> Vec<TimedWord> {
    let mut words = Vec::new();
    for utterance in utterances {
        if utterance.words.is_empty() {
            // The provider gave no word timings: the utterance stands as one word.
            if !utterance.text.trim().is_empty() {
                words.push(TimedWord {
                    text: utterance.text.clone(),
                    start_ms: window_ms(utterance.start_s),
                    end_ms: window_ms(utterance.end_s),
                });
            }
            continue;
        }
        words.extend(utterance.words.iter().map(|word| TimedWord {
            text: word.text.clone(),
            start_ms: window_ms(word.start_s),
            end_ms: window_ms(word.end_s),
        }));
    }
    words
}

/// Seconds from the window's first sample as whole milliseconds.
fn window_ms(seconds: f64) -> u32 {
    let ms = (seconds * 1_000.0).round().clamp(0.0, f64::from(u32::MAX));
    // Clamped to the type's range above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole_ms = ms as u32;
    whole_ms
}

fn voices_of(stem: stem_timing::Stem) -> StemVoices {
    match stem {
        stem_timing::Stem::Mic => StemVoices::OnePerson,
        stem_timing::Stem::Remote => StemVoices::Several,
    }
}

fn line_stem(stem: stem_timing::Stem) -> lifefs_core::Stem {
    match stem {
        stem_timing::Stem::Mic => lifefs_core::Stem::Local,
        stem_timing::Stem::Remote => lifefs_core::Stem::Remote,
    }
}

/// Puts the line in the outbox. The outbox keeps one row per `(source, external_id)`, so a line
/// a killed run already wrote stays as it is.
fn enqueue_line(
    outbox: &Outbox,
    line: &CallAudioLine,
    observed_at: Timestamp,
) -> Result<(), DesktopJobError> {
    let body = serde_json::to_string(line).map_err(DesktopJobError::LineJson)?;
    outbox.enqueue(PendingUpload {
        source: SourceKind::CallAudio,
        external_id: line.external_id(),
        stream_key: line.call_key().as_str().to_owned(),
        observed_at,
        body,
    })?;
    Ok(())
}
