//! One run over a call's windows: the engine that hears each window, and the run's Deepgram
//! fallback. Deepgram gets the window's speech only, with silences over `MAX_KEPT_SILENCE_MS`
//! cut out.

use std::path::Path;

use lifefs_core::{SttProvider, TimedWord};
use lifefs_stt::{
    DEEPGRAM_MULTI_LANGUAGE, DeepgramProxy, LocalReply, ReplyCache, ReplyCacheKey, SilenceCut,
    SpeechSpan, SpeechToText, SttError, Utterance, read_utterances,
};
use lifefs_stt_local::{Parakeet, SpeechDetector};

use super::CallEngines;
use super::spoken_language::WindowEngine;
use crate::error::DesktopJobError;
use crate::language::{CallSpeech, SpeechRoute};
use crate::queue::ClaimedJob;
use crate::stems::StemWindow;
use crate::step_record::REPLY_FOLDER_NAME;

/// Less speech than this (0.5 s of 16 kHz samples) is not worth a Deepgram request.
const MIN_REQUEST_SAMPLES: usize = 8_000;

/// Whether this run still asks Deepgram. One failure ends it for the run: the next request
/// would meet the same server.
pub(super) enum Fallback {
    Open,
    Failed(SttError),
}

pub(super) enum Heard {
    Words {
        provider: SttProvider,
        words: Vec<TimedWord>,
        /// What the voice detector marked as speech in the window.
        speech: Vec<SpeechSpan>,
    },
    /// The window has speech for Deepgram, and Deepgram gave no reply in this run.
    AwaitsDeepgram,
}

pub(super) struct WindowRun<'run> {
    job: &'run ClaimedJob,
    parakeet: Option<&'run Parakeet>,
    detector: &'run SpeechDetector,
    /// Deepgram in the call's language.
    deepgram: DeepgramProxy,
    /// Deepgram in `multi`, for the windows the spoken-language check found not English.
    multi: DeepgramProxy,
    route: SpeechRoute,
    fallback: Fallback,
}

impl<'run> WindowRun<'run> {
    pub(super) fn new(
        job: &'run ClaimedJob,
        engines: &CallEngines<'run>,
        speech: CallSpeech,
    ) -> Self {
        Self {
            job,
            parakeet: engines.parakeet,
            detector: engines.detector,
            deepgram: match speech.language.deepgram_code() {
                Some(code) => engines.deepgram.in_language(code),
                // The `OnMacOnly` route, which never asks Deepgram.
                None => engines.deepgram.clone(),
            },
            multi: engines.deepgram.in_language(DEEPGRAM_MULTI_LANGUAGE),
            route: speech.route,
            fallback: Fallback::Open,
        }
    }

    /// The first Deepgram failure of the run, once every window had its turn.
    ///
    /// # Errors
    ///
    /// `Speech` with that failure.
    pub(super) fn ended(self) -> Result<(), DesktopJobError> {
        match self.fallback {
            Fallback::Open => Ok(()),
            Fallback::Failed(error) => Err(DesktopJobError::Speech(error)),
        }
    }

    /// The window heard on the call's route.
    pub(super) fn heard(&mut self, window: &StemWindow) -> Result<Heard, DesktopJobError> {
        let samples = read_window(window)?;
        self.heard_on_route(&samples)
    }

    /// The window heard by Deepgram in `multi`. `pinned_speech` is what the spoken-language check
    /// already found in the window; with `None` the detector runs here.
    pub(super) fn heard_in_multi(
        &mut self,
        window: &StemWindow,
        pinned_speech: Option<Vec<SpeechSpan>>,
    ) -> Result<Heard, DesktopJobError> {
        let samples = read_window(window)?;
        let spans = match pinned_speech {
            Some(spans) => spans,
            None => self.detector.speech_spans(&samples)?,
        };
        self.heard_by_deepgram(&samples, spans, WindowEngine::DeepgramMulti)
    }

    fn heard_on_route(&mut self, samples: &[i16]) -> Result<Heard, DesktopJobError> {
        match self.route {
            SpeechRoute::OnMac | SpeechRoute::OnMacOnly => {
                // `pinned_speech` gives an on-Mac route only with Parakeet loaded.
                let parakeet = self
                    .parakeet
                    .ok_or(DesktopJobError::SpeechModelNotInstalled)?;
                let local = LocalReply::read(&heard_reply(parakeet, &self.job.folder, samples)?)?;
                let words = timed_words(&local.utterances);
                // Audio leaves the Mac only when the voice detector found speech that Parakeet
                // could not put into words. Loudness is no reason: key clicks and hold music
                // are loud.
                if words.is_empty() && local.has_speech() && self.route.falls_back_to_deepgram() {
                    self.ask_deepgram(samples, local.speech_spans, WindowEngine::CallRoute)
                } else {
                    Ok(Heard::Words {
                        provider: SttProvider::Parakeet,
                        words,
                        speech: local.speech_spans,
                    })
                }
            }
            SpeechRoute::Deepgram => {
                let spans = self.detector.speech_spans(samples)?;
                self.heard_by_deepgram(samples, spans, WindowEngine::CallRoute)
            }
        }
    }

    /// Deepgram's words for the window's speech; a window with none gets an empty line and no
    /// request.
    fn heard_by_deepgram(
        &mut self,
        samples: &[i16],
        spans: Vec<SpeechSpan>,
        engine: WindowEngine,
    ) -> Result<Heard, DesktopJobError> {
        if spans.is_empty() {
            return Ok(Heard::Words {
                provider: SttProvider::Deepgram,
                words: Vec::new(),
                speech: spans,
            });
        }
        self.ask_deepgram(samples, spans, engine)
    }

    fn ask_deepgram(
        &mut self,
        samples: &[i16],
        spans: Vec<SpeechSpan>,
        engine: WindowEngine,
    ) -> Result<Heard, DesktopJobError> {
        match self.fallback {
            Fallback::Failed(_) => return Ok(Heard::AwaitsDeepgram),
            Fallback::Open => {}
        }
        let deepgram = match engine {
            WindowEngine::CallRoute => &self.deepgram,
            WindowEngine::DeepgramMulti => &self.multi,
        };
        let cut = SilenceCut::of(samples, &spans);
        if cut.samples().len() < MIN_REQUEST_SAMPLES {
            return Ok(Heard::Words {
                provider: SttProvider::Deepgram,
                words: Vec::new(),
                speech: spans,
            });
        }
        let reply = match heard_reply(deepgram, &self.job.folder, cut.samples()) {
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

fn read_window(window: &StemWindow) -> Result<Vec<i16>, DesktopJobError> {
    Ok(lifefs_stt::ogg_opus::read_stem_samples(
        &window.wav_path,
        window.start_sample,
        window.sample_count,
    )?)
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
    engine.check_reachable()?;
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
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the u32 range above"
    )]
    let whole_ms = ms as u32;
    whole_ms
}
