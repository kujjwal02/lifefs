//! The diarise step: who spoke when on the remote stem, and one voice vector per speaker. The
//! mic stem holds one person, the owner, so it is not diarised.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, SpeakerTurn, VoiceEmbedding};
use lifefs_diarize::Pyannote;
use lifefs_outbox::Outbox;
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::speaker_models::{SpeakerModelInstall, SpeakerModels, SpeakerStep, SpeakerStepSkip};
use crate::stems::{CaptureSpan, StemWindow, call_windows};
use crate::step_record::{save_record, saved_record};
use crate::transcribe::enqueue_line;

/// The speakers of a diarised call. It holds voice vectors, so it stays in the call folder.
const DIARIZATION_FILE_NAME: &str = "diarization.json";

#[derive(Serialize, Deserialize)]
struct CallSpeakers {
    turns: Vec<SpeakerTurn>,
    voices: Vec<VoiceEmbedding>,
}

/// Diarises the call's remote stem once and writes the `Diarization` line. A folder that holds
/// the record is not diarised again. With no diarise models on disk the step is skipped and
/// writes nothing.
///
/// # Errors
///
/// Returns `Diarize` when installed models do not load or a stem does not separate, `Stems`,
/// `TooManySpeakers`, `WriteFile` for the record, or `Outbox`.
pub(crate) fn diarize_call(
    job: &ClaimedJob,
    models: &mut SpeakerModels,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<SpeakerStep, DesktopJobError> {
    let speakers =
        if let Some(speakers) = saved_record::<CallSpeakers>(&job.folder, DIARIZATION_FILE_NAME) {
            speakers
        } else {
            let pyannote = match models.installed()? {
                SpeakerModelInstall::NotInstalled => {
                    return Ok(SpeakerStep::Skipped {
                        reason: SpeakerStepSkip::ModelsNotInstalled,
                    });
                }
                SpeakerModelInstall::Loaded(pyannote) => pyannote,
            };
            let speakers = separate_remote_stem(job, pyannote, capture.started_at)?;
            save_record(&job.folder, DIARIZATION_FILE_NAME, &speakers)?;
            speakers
        };
    let line = CallAudioLine::Diarization {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
        turns: speakers.turns,
        voices: speakers.voices,
    };
    enqueue_line(outbox, &line, capture.ended_at)?;
    Ok(SpeakerStep::Diarized)
}

fn separate_remote_stem(
    job: &ClaimedJob,
    pyannote: &Pyannote,
    capture_started_at: Timestamp,
) -> Result<CallSpeakers, DesktopJobError> {
    let windows = call_windows(&job.folder)?;
    let mut speakers = CallSpeakers {
        turns: Vec::new(),
        voices: Vec::new(),
    };
    // A capture that restarted has one remote file per segment. Each file is separated alone.
    for segment_start in windows
        .iter()
        .filter(|window| is_remote_segment_start(window))
    {
        let (turns, voices) = pyannote.separate(&segment_start.wav_path)?;
        let segment_offset_ms = ms_between(capture_started_at, segment_start.window_started_at);
        // The model numbers the speakers of each file from 0. A segment's numbers start past
        // those of the segments before it, so two people never share a number. One person in
        // two segments holds two numbers; the server joins them by voice.
        let first_speaker = speakers.voices.len().max(speaker_count(&speakers.turns));
        let renumbered = |speaker: u8| {
            u8::try_from(first_speaker + usize::from(speaker)).map_err(|_| {
                DesktopJobError::TooManySpeakers {
                    folder: job.folder.clone(),
                }
            })
        };
        for turn in turns {
            speakers.turns.push(SpeakerTurn {
                speaker: renumbered(turn.speaker)?,
                start_ms: turn.start_ms.saturating_add(segment_offset_ms),
                end_ms: turn.end_ms.saturating_add(segment_offset_ms),
            });
        }
        for voice in voices {
            speakers.voices.push(VoiceEmbedding {
                speaker: renumbered(voice.speaker)?,
                model: voice.model,
                vector: voice.vector,
            });
        }
    }
    Ok(speakers)
}

/// Whether `window` is the first window of a remote stem file.
fn is_remote_segment_start(window: &StemWindow) -> bool {
    match window.stem {
        stem_timing::Stem::Remote => window.start_sample == 0,
        stem_timing::Stem::Mic => false,
    }
}

/// One past the highest speaker number in `turns`.
fn speaker_count(turns: &[SpeakerTurn]) -> usize {
    turns
        .iter()
        .map(|turn| usize::from(turn.speaker) + 1)
        .max()
        .unwrap_or(0)
}

fn ms_between(earlier: Timestamp, later: Timestamp) -> u32 {
    let ms = later
        .as_millisecond()
        .saturating_sub(earlier.as_millisecond());
    u32::try_from(ms.max(0)).unwrap_or(u32::MAX)
}
