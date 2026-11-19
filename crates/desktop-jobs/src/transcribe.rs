//! One call folder's job: every window of every stem through Parakeet, a window Parakeet leaves
//! empty through Deepgram, each window one line in the outbox, then one closing line.
//!
//! A killed run starts over from the first window. Saved replies answer the windows it already
//! did, and the outbox keeps one row per line id, so no line is written twice.
//!
//! The retry rule. A run writes the line of every window it can answer. When a Deepgram request
//! fails, the run asks Deepgram for no later window, still writes the lines Parakeet answers,
//! and ends with that failure and no `TranscriptsComplete`: the closing line is written only
//! when every window has a line. What happens next follows the failure:
//! - network, timeout, 408, 429 and 5xx (503 and 504 included): the job waits 30 s, doubling to
//!   600 s, and fails as `RetriesSpent` after 12 runs;
//! - 409, the server holds no Deepgram key: the job waits 600 s per run, with no limit;
//! - 401: the host reads the device token file again and runs the job once more; a second 401,
//!   and 400, 402 and 403, fail the job as `Refused`.
//!
//! The user requeues a failed job with `DesktopJobQueue::requeue_failed`.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, SourceKind, SttProvider, TimedWord};
use lifefs_outbox::{Outbox, PendingUpload};
use lifefs_stt::{DeepgramProxy, LocalReply, ReplyCacheKey, SpeechToText, StemVoices, Utterance};
use lifefs_stt_local::Parakeet;

use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::replies::{save_reply, saved_reply};
use crate::stems::{StemWindow, call_windows};

/// Runs the speech-to-text step to its end and returns how many window lines the call has.
///
/// # Errors
///
/// Returns the first local error at once, or the first Deepgram failure after every other
/// window has its line. `Speech` carries the provider's failure, which decides whether the job
/// is tried again.
pub fn run_call_media(
    job: &ClaimedJob,
    parakeet: &Parakeet,
    deepgram: &DeepgramProxy,
    outbox: &Outbox,
) -> Result<usize, DesktopJobError> {
    let windows = call_windows(&job.folder)?;
    let mut fallback = Fallback::Open;
    for window in &windows {
        let (line, fallback_after) = window_line(job, parakeet, deepgram, window, fallback)?;
        fallback = fallback_after;
        match line {
            WindowLine::Heard(line) => enqueue_line(outbox, &line, window.window_started_at)?,
            WindowLine::AwaitsFallback => {}
        }
    }
    match fallback {
        Fallback::Open => {}
        Fallback::Failed(error) => return Err(DesktopJobError::Speech(error)),
    }
    // The line's id holds `at`, so a resumed run must compute the same time: the wall time of
    // the capture's last sample, never the time of the run.
    let capture_ended_at = windows
        .iter()
        .map(StemWindow::ended_at)
        .max()
        .ok_or_else(|| DesktopJobError::NoAudio {
            folder: job.folder.clone(),
        })?;
    let complete = CallAudioLine::TranscriptsComplete {
        call_key: job.call_key.clone(),
        at: capture_ended_at,
    };
    enqueue_line(outbox, &complete, capture_ended_at)?;
    Ok(windows.len())
}

/// Whether this run still asks Deepgram. One failure ends it for the run: the next request
/// would meet the same server.
enum Fallback {
    Open,
    Failed(lifefs_stt::SttError),
}

enum WindowLine {
    Heard(CallAudioLine),
    /// Parakeet found speech and no words, and Deepgram gave no reply in this run.
    AwaitsFallback,
}

fn window_line(
    job: &ClaimedJob,
    parakeet: &Parakeet,
    deepgram: &DeepgramProxy,
    window: &StemWindow,
    fallback: Fallback,
) -> Result<(WindowLine, Fallback), DesktopJobError> {
    let samples = lifefs_stt::ogg_opus::read_stem_samples(
        &window.wav_path,
        window.start_sample,
        window.sample_count,
    )?;
    let voices = voices_of(window.stem);
    let local = LocalReply::read(&heard_reply(parakeet, &job.folder, &samples, voices)?)?;
    let parakeet_words = timed_words(&local.utterances);
    // Audio leaves the Mac only when the local VAD found speech that Parakeet could not put
    // into words. Loudness is no reason: key clicks and hold music are loud.
    let (provider, words) = if parakeet_words.is_empty() && local.speech_ms > 0 {
        match fallback {
            Fallback::Failed(error) => {
                return Ok((WindowLine::AwaitsFallback, Fallback::Failed(error)));
            }
            Fallback::Open => {}
        }
        let reply = match heard_reply(deepgram, &job.folder, &samples, voices) {
            Ok(reply) => reply,
            Err(DesktopJobError::Speech(error)) => {
                return Ok((WindowLine::AwaitsFallback, Fallback::Failed(error)));
            }
            Err(error) => return Err(error),
        };
        let utterances = deepgram.kind().utterances(&reply)?;
        (SttProvider::Deepgram, timed_words(&utterances))
    } else {
        (SttProvider::Parakeet, parakeet_words)
    };
    let line = CallAudioLine::TranscriptWindow {
        call_key: job.call_key.clone(),
        stem: line_stem(window.stem),
        window: window.window,
        window_started_at: window.window_started_at,
        provider,
        words,
    };
    Ok((WindowLine::Heard(line), fallback))
}

/// The reply of `engine` to `samples`, from a saved reply when one answers the same request.
/// The reply reads with the engine's `ProviderKind::utterances`.
fn heard_reply(
    engine: &impl SpeechToText,
    folder: &Path,
    samples: &[i16],
    voices: StemVoices,
) -> Result<serde_json::Value, DesktopJobError> {
    let key = ReplyCacheKey::of(engine, voices, samples);
    let kind = engine.kind();
    if let Some(reply) = saved_reply(folder, &key)
        && kind.utterances(&reply).is_ok()
    {
        return Ok(reply);
    }
    let audio = engine.encode(samples)?;
    let reply = engine.transcribe(&audio, voices)?;
    // A reply saved unread would pass for a cache hit and fail every later run.
    kind.utterances(&reply)?;
    save_reply(folder, &key, &reply)?;
    Ok(reply)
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
pub(crate) fn enqueue_line(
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
