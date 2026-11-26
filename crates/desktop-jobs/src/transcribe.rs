//! The transcribe step: every window of every stem becomes one `TranscriptWindow` line in the
//! outbox, then one `TranscriptsComplete` line closes the call's transcript.
//!
//! The call language picks the route (`SpeechRoute`), pinned at the first run. On the Mac,
//! Parakeet hears each window and Deepgram hears a window Parakeet found speech in and put no
//! words to, unless Deepgram does not take the language. For a language Parakeet does not
//! cover, Deepgram hears every window with speech. Deepgram gets the window's
//! speech only: silences over `MAX_KEPT_SILENCE_MS` are cut out, and a window with no speech
//! gets an empty line and no request.
//!
//! A killed run starts over from the first window. Saved replies in `stt/` answer the windows it
//! already did, and the outbox keeps one row per line id, so no line is written twice. Once the
//! closing line is in the outbox, the step saves its record and deletes `stt/`.
//!
//! The retry rule. A run writes the line of every window it can answer. When a Deepgram request
//! fails, the run asks Deepgram for no later window, still writes the lines Parakeet answers,
//! and ends with that failure and no `TranscriptsComplete`. `failure_event` reads the failure's
//! class: a passing one waits 30 s doubling to 600 s, up to 12 runs; a spent server budget waits
//! for its `Retry-After` and spends no attempt; one only the owner clears (no device token, a
//! refused token, no Deepgram key at the server, a key Deepgram refused) waits for the owner and
//! spends no attempt; a refusal fails the job as `Refused`.

#[expect(
    dead_code,
    reason = "the window loop calls it once TranscriptWindow carries heard_as (decision 120)"
)]
mod spoken_language;

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, SourceKind, SttProvider, TimedWord, WindowAudio, WindowSpan};
use lifefs_outbox::{Outbox, PendingUpload};
use lifefs_stt::{
    DeepgramProxy, LocalReply, ReplyCache, ReplyCacheKey, SilenceCut, SpeechSpan, SpeechToText,
    SttError, Utterance, read_utterances,
};
use lifefs_stt_local::{Parakeet, SpeechDetector};
use serde::{Deserialize, Serialize};

use crate::call_job::JobProgress;
use crate::error::DesktopJobError;
use crate::job::{DesktopJobId, JobStep};
use crate::language::{CallSpeech, SpeechRoute, pinned_speech};
use crate::queue::ClaimedJob;
use crate::stems::{CaptureSpan, StemWindow, call_windows};
use crate::step_record::{
    REPLY_FOLDER_NAME, TRANSCRIPT_RECORD_FILE_NAME, delete_saved_replies, save_record, saved_record,
};

/// What a finished transcribe step wrote. No words: the lines are in the outbox.
#[derive(Serialize, Deserialize)]
struct TranscriptRecord {
    windows: u32,
}

/// What the host gives the transcribe step: its two engines and the settings that name the call
/// language.
pub(crate) struct CallEngines<'host> {
    /// `None` when only the voice detector is installed: then only the Deepgram route runs.
    pub parakeet: Option<&'host Parakeet>,
    pub detector: &'host SpeechDetector,
    /// The host's proxy client. Each call asks a copy set to its own language.
    pub deepgram: &'host DeepgramProxy,
    pub desktop_settings: Option<&'host Path>,
}

/// Runs the transcribe step to its end and returns how many window lines the call has. A folder
/// that holds the step's record is not transcribed again.
///
/// # Errors
///
/// Returns the first local error at once, or the first Deepgram failure after every other
/// window has its line. `Speech` carries the provider's failure, which decides whether the job
/// is tried again. `LanguageNeedsLocalModel` when the loaded model cannot hear the language.
pub(crate) fn transcribe_call(
    job: &ClaimedJob,
    engines: &CallEngines<'_>,
    outbox: &Outbox,
    capture: &CaptureSpan,
    progress: &JobProgress<'_>,
) -> Result<u32, DesktopJobError> {
    if let Some(record) =
        saved_record::<TranscriptRecord>(&job.folder, TRANSCRIPT_RECORD_FILE_NAME)?
    {
        return Ok(record.windows);
    }
    let windows = call_windows(&job.folder)?;
    let window_count = u32::try_from(windows.len()).unwrap_or(u32::MAX);
    if windows.is_empty() {
        // A video-only call needs no language or route.
        return close_transcript(job, outbox, capture, window_count);
    }
    let speech = pinned_speech(&job.folder, engines.desktop_settings, engines.parakeet)?;
    log_route(job.job_id, speech);
    let mut run = WindowRun {
        job,
        parakeet: engines.parakeet,
        detector: engines.detector,
        deepgram: match speech.language.deepgram_code() {
            Some(code) => engines.deepgram.in_language(code),
            // The `OnMacOnly` route, which never asks Deepgram.
            None => engines.deepgram.clone(),
        },
        route: speech.route,
        fallback: Fallback::Open,
    };
    for (index, window) in (0..).zip(&windows) {
        progress.started(JobStep::Transcribe {
            window: index,
            windows: window_count,
        })?;
        match run.heard(window)? {
            Heard::Words {
                provider,
                words,
                speech,
            } => {
                let line = CallAudioLine::TranscriptWindow {
                    call_key: job.call_key.clone(),
                    stem: stem_writer::core_stem(window.stem),
                    window: window.window,
                    window_started_at: window.window_started_at,
                    provider,
                    words,
                    audio: Some(window_audio(window.sample_count, &speech)),
                };
                enqueue_line(outbox, &line, window.window_started_at)?;
            }
            Heard::AwaitsDeepgram => {}
        }
    }
    match run.fallback {
        Fallback::Open => {}
        Fallback::Failed(error) => return Err(DesktopJobError::Speech(error)),
    }
    close_transcript(job, outbox, capture, window_count)
}

/// Writes the closing line, saves the step's record and deletes the saved replies.
fn close_transcript(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture: &CaptureSpan,
    window_count: u32,
) -> Result<u32, DesktopJobError> {
    // The line's id holds `at`, so a resumed run must compute the same time: the wall time of
    // the capture's end, never the time of the run. A video-only call closes an empty
    // transcript, so the server does not wait for one.
    let complete = CallAudioLine::TranscriptsComplete {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
    };
    enqueue_line(outbox, &complete, capture.ended_at)?;
    let record = TranscriptRecord {
        windows: window_count,
    };
    save_record(&job.folder, TRANSCRIPT_RECORD_FILE_NAME, &record)?;
    delete_saved_replies(&job.folder)?;
    Ok(window_count)
}

/// Whether this run still asks Deepgram. One failure ends it for the run: the next request
/// would meet the same server.
enum Fallback {
    Open,
    Failed(SttError),
}

enum Heard {
    Words {
        provider: SttProvider,
        words: Vec<TimedWord>,
        /// What the voice detector marked as speech in the window.
        speech: Vec<SpeechSpan>,
    },
    /// The window has speech for Deepgram, and Deepgram gave no reply in this run.
    AwaitsDeepgram,
}

struct WindowRun<'run> {
    job: &'run ClaimedJob,
    parakeet: Option<&'run Parakeet>,
    detector: &'run SpeechDetector,
    deepgram: DeepgramProxy,
    route: SpeechRoute,
    fallback: Fallback,
}

impl WindowRun<'_> {
    fn heard(&mut self, window: &StemWindow) -> Result<Heard, DesktopJobError> {
        let samples = lifefs_stt::ogg_opus::read_stem_samples(
            &window.wav_path,
            window.start_sample,
            window.sample_count,
        )?;
        match self.route {
            SpeechRoute::OnMac | SpeechRoute::OnMacOnly => {
                // `pinned_speech` gives an on-Mac route only with Parakeet loaded.
                let parakeet = self
                    .parakeet
                    .ok_or(DesktopJobError::SpeechModelNotInstalled)?;
                let local = LocalReply::read(&heard_reply(parakeet, &self.job.folder, &samples)?)?;
                let words = timed_words(&local.utterances);
                // Audio leaves the Mac only when the voice detector found speech that Parakeet
                // could not put into words. Loudness is no reason: key clicks and hold music
                // are loud.
                if words.is_empty() && local.has_speech() && self.route.falls_back_to_deepgram() {
                    self.ask_deepgram(&samples, local.speech_spans)
                } else {
                    Ok(Heard::Words {
                        provider: SttProvider::Parakeet,
                        words,
                        speech: local.speech_spans,
                    })
                }
            }
            SpeechRoute::Deepgram => {
                let spans = self.detector.speech_spans(&samples)?;
                if spans.is_empty() {
                    return Ok(Heard::Words {
                        provider: SttProvider::Deepgram,
                        words: Vec::new(),
                        speech: spans,
                    });
                }
                self.ask_deepgram(&samples, spans)
            }
        }
    }

    fn ask_deepgram(
        &mut self,
        samples: &[i16],
        spans: Vec<SpeechSpan>,
    ) -> Result<Heard, DesktopJobError> {
        match self.fallback {
            Fallback::Failed(_) => return Ok(Heard::AwaitsDeepgram),
            Fallback::Open => {}
        }
        let cut = SilenceCut::of(samples, &spans);
        let reply = match heard_reply(&self.deepgram, &self.job.folder, cut.samples()) {
            Ok(reply) => reply,
            Err(DesktopJobError::Speech(error)) => {
                self.fallback = Fallback::Failed(error);
                return Ok(Heard::AwaitsDeepgram);
            }
            Err(error) => return Err(error),
        };
        let utterances = read_utterances(SttProvider::Deepgram, &reply)?;
        Ok(Heard::Words {
            provider: SttProvider::Deepgram,
            words: timed_words(&cut.window_times(utterances)),
            speech: spans,
        })
    }
}

/// The reply of `engine` to `samples`, from a saved reply when one answers the same request.
fn heard_reply(
    engine: &impl SpeechToText,
    folder: &Path,
    samples: &[i16],
) -> Result<serde_json::Value, DesktopJobError> {
    let key = ReplyCacheKey::of(engine, samples);
    let provider = engine.kind();
    let cache = ReplyCache::at(folder.join(REPLY_FOLDER_NAME));
    if let Some(reply) = cache.saved(&key)?
        && read_utterances(provider, &reply).is_ok()
    {
        return Ok(reply);
    }
    let audio = engine.encode(samples)?;
    let reply = engine.transcribe(&audio)?;
    // A reply saved unread would pass for a cache hit and fail every later run.
    read_utterances(provider, &reply)?;
    cache.save(&key, &reply)?;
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

/// `read_stem_samples` gives 16 kHz mono, so a millisecond is 16 samples.
const SAMPLES_PER_MS: u64 = 16;

/// The window's length and its speech, as the `TranscriptWindow` line carries them.
fn window_audio(sample_count: u64, speech: &[SpeechSpan]) -> WindowAudio {
    let ms = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    WindowAudio {
        length_ms: ms(sample_count / SAMPLES_PER_MS),
        speech: speech
            .iter()
            .map(|span| WindowSpan {
                start_ms: ms(span.start_ms),
                end_ms: ms(span.end_ms),
            })
            .collect(),
    }
}

fn log_route(job_id: DesktopJobId, speech: CallSpeech) {
    tracing::info!(
        job.id = job_id.as_i64(),
        stt.language = speech.language.code(),
        stt.route = speech.route.as_str(),
        "the call language picked the speech route"
    );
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
