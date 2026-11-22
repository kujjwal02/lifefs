//! The front matter of a note mc wrote: the YAML block between the note's opening `---` line and
//! the next `---` line. Only the keys the transcript needs are read; mc writes many more. Problems
//! name the key, never its value.

use lifefs_core::TranscriptOrigin;
use lifefs_core::legacy::{LegacySttReason, LegacyTranscription};
use serde::Deserialize;

use crate::report::ProblemKind;

/// The keys the transcript needs, as YAML gives them.
#[derive(Deserialize)]
pub(crate) struct FrontMatter {
    pub meeting_id: Option<i64>,
    source: Option<String>,
    meeting_url: Option<String>,
    transcription: Option<String>,
    transcription_provider: Option<String>,
    transcription_reason: Option<String>,
    transcription_minutes: Option<f64>,
    transcription_error: Option<String>,
}

/// What the front matter gives a transcript of the note's own meeting.
pub(crate) struct NoteFront {
    pub origin: TranscriptOrigin,
    pub meeting_url: Option<String>,
    pub transcription: LegacyTranscription,
}

const fn fault(field: &'static str, reason: &'static str) -> ProblemKind {
    ProblemKind::NoteFrontMatter { field, reason }
}

/// The note's front matter. mc wrote every note with LF line ends and no byte order mark, so a
/// note without them was edited outside mc and is reported, not guessed at.
pub(crate) fn read(text: &str) -> Result<FrontMatter, ProblemKind> {
    if text.starts_with('\u{feff}') {
        return Err(fault("block", "follows a byte order mark"));
    }
    if text.contains("\r\n") {
        return Err(fault("block", "has CRLF line ends"));
    }
    let rest = text.strip_prefix("---\n").ok_or(fault(
        "block",
        "is missing: the note does not start with a `---` line",
    ))?;
    let block = rest
        .find("\n---\n")
        .and_then(|end| rest.get(..end))
        .ok_or(fault("block", "has no closing `---` line"))?;
    serde_saphyr::from_str(block).map_err(|_| {
        fault(
            "block",
            "is not YAML whose meeting_id is an integer and transcription_minutes a number",
        )
    })
}

impl FrontMatter {
    /// The keys checked, once the note is known to be the meeting's own.
    pub(crate) fn into_note_front(self) -> Result<NoteFront, ProblemKind> {
        let origin = self
            .source
            .as_deref()
            .and_then(|source| source.parse::<TranscriptOrigin>().ok())
            .ok_or(fault("source", "is not a transcript source lifefs knows"))?;
        let transcription = self.transcription()?;
        Ok(NoteFront {
            origin,
            meeting_url: self.meeting_url,
            transcription,
        })
    }

    /// The `transcription*` keys, as lifefs's projector writes them.
    fn transcription(&self) -> Result<LegacyTranscription, ProblemKind> {
        let Some(kind) = self.transcription.as_deref() else {
            return Ok(LegacyTranscription::Captions);
        };
        let provider_label = self.transcription_provider.clone().ok_or(fault(
            "transcription_provider",
            "is missing beside transcription",
        ))?;
        let reason = self
            .transcription_reason
            .as_deref()
            .map(str::parse::<LegacySttReason>)
            .transpose()
            .map_err(|_| fault("transcription_reason", "is not a reason lifefs knows"))?;
        match kind {
            "pending" => Ok(LegacyTranscription::Pending {
                provider_label,
                reason,
            }),
            "captions" => Ok(LegacyTranscription::CaptionsKept {
                provider_label,
                reason,
                error: self.transcription_error.clone().ok_or(fault(
                    "transcription_error",
                    "is missing beside transcription: captions",
                ))?,
            }),
            speech => {
                let provider = provider_label
                    .split_once('/')
                    .map(|(provider, _)| provider.to_owned())
                    .ok_or(fault(
                        "transcription_provider",
                        "is not `<provider>/<model>`",
                    ))?;
                let has_caption_lines = speech == "mixed";
                if !has_caption_lines && speech != provider {
                    return Err(fault(
                        "transcription",
                        "is not pending, captions, mixed or the provider's name",
                    ));
                }
                Ok(LegacyTranscription::Speech {
                    provider_label,
                    provider,
                    reason: reason.ok_or(fault(
                        "transcription_reason",
                        "is missing beside speech-to-text lines",
                    ))?,
                    speech_min: self.transcription_minutes.ok_or(fault(
                        "transcription_minutes",
                        "is missing beside speech-to-text lines",
                    ))?,
                    has_caption_lines,
                })
            }
        }
    }
}
