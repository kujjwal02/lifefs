//! The diarise step: who spoke when on the remote stem, and one voice vector per speaker. The
//! mic stem holds one person, the owner, so it is not diarised.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, SpeakerTurn, Stem, VoiceEmbedding};
use lifefs_diarize::{Pyannote, StemSegment};
use lifefs_outbox::Outbox;
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::speaker_models::{SpeakerModelInstall, SpeakerModels, SpeakerStep, SpeakerStepSkip};
use crate::stems::{CaptureSpan, StemWindow, call_windows};
use crate::step_record::{DIARIZATION_FILE_NAME, save_record, saved_record};
use crate::transcribe::enqueue_line;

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
/// Returns `Diarize` when installed models do not load, a stem does not separate or the call
/// has over 256 speakers, `Stems`, `UnreadableRecord` or `WriteFile` for the record, or
/// `Outbox`.
pub(crate) fn diarize_call(
    job: &ClaimedJob,
    models: &mut SpeakerModels,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<SpeakerStep, DesktopJobError> {
    let speakers =
        if let Some(speakers) = saved_record::<CallSpeakers>(&job.folder, DIARIZATION_FILE_NAME)? {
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
        // Only the remote stem is separated: the mic holds the owner alone.
        stem: Stem::Remote,
        at: capture.ended_at,
        turns: speakers.turns,
        voices: speakers.voices,
    };
    enqueue_line(outbox, &line, capture.ended_at)?;
    Ok(SpeakerStep::Diarized)
}

/// The remote stem files of the call, each with its offset from the capture's start. A capture
/// that restarted has one per segment; `separate_segments` joins one person across them.
fn separate_remote_stem(
    job: &ClaimedJob,
    pyannote: &Pyannote,
    capture_started_at: Timestamp,
) -> Result<CallSpeakers, DesktopJobError> {
    let windows = call_windows(&job.folder)?;
    let segments: Vec<StemSegment<'_>> = windows
        .iter()
        .filter(|window| is_remote_segment_start(window))
        .map(|segment_start| StemSegment {
            wav_path: &segment_start.wav_path,
            offset_ms: ms_between(capture_started_at, segment_start.window_started_at),
        })
        .collect();
    let (turns, voices) = pyannote.separate_segments(&segments)?;
    Ok(CallSpeakers { turns, voices })
}

/// Whether `window` is the first window of a remote stem file.
fn is_remote_segment_start(window: &StemWindow) -> bool {
    match window.stem {
        stem_timing::Stem::Remote => window.start_sample == 0,
        stem_timing::Stem::Mic => false,
    }
}

fn ms_between(earlier: Timestamp, later: Timestamp) -> u32 {
    let ms = later
        .as_millisecond()
        .saturating_sub(earlier.as_millisecond());
    u32::try_from(ms.max(0)).unwrap_or(u32::MAX)
}
