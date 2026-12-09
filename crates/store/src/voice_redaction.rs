//! The one exception to immutable observations: erasing voice vectors from stored `Diarization`
//! call audio lines (decision 58).
//!
//! When the owner makes lifefs forget a person's voice, the vectors of that person's speakers
//! must leave the observations too, or the voiceprint could be rebuilt from them.
//! [`redact_voice_vectors`] removes the `voices` entries of the person's speakers and nothing
//! else: the line, its time and its speaker turns stay, so transcripts keep their speaker
//! labels. The row's bytes, body and content hash change together, and
//! `observation_voice_redactions` records each erased vector by observation, speaker number and
//! UTC time. No vector reaches a log or an error text.
//!
//! A call can hold several diarization lines, and two lines may number the speakers apart. Each
//! speaker to erase has one reference voice: the voice stored from it, or else its vector in the
//! call's naming line ([`crate::call_audio::DiarizationLines::naming`]), which the speaker
//! numbers name. A speaker with neither, such as one erased by an earlier forget, or a call whose
//! pinned line moved away, erases nothing; another line's
//! number may name someone else. With a reference from the naming line, that line loses the
//! speaker's number. Each line loses the one vector the caller's `same_voice_in` picks as the
//! reference's voice.
//!
//! A diarization line stored after the forget, under another id, is stripped at intake by
//! [`strip_redacted_in`]. A line that moves into the call later is stripped by
//! [`strip_call_in`], from the write that moved it.
//!
//! The desktop's copies of the line keep their vectors. [`desktop`] lists the redacted lines
//! for the desktop erase of decision 87.

mod desktop;
mod strip;

use std::collections::{BTreeMap, BTreeSet};

use lifefs_core::{CallAudioLine, CallId, ObservationId, VoiceEmbedding};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::call_audio::{
    NamingPin, OwnedLine, naming_pin_in, naming_position, owned_diarization_lines,
};
use crate::{Result, calls};
pub use desktop::{DesktopVoiceErase, desktop_voice_erases};
pub(crate) use strip::{strip_call_in, strip_redacted_in};

/// What [`redact_voice_vectors`] erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceRedaction {
    /// Voice vectors removed from stored lines by this call. Zero on a repeat.
    pub erased_vectors: u64,
}

/// One speaker whose voice vectors are erased.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceToErase {
    pub call: CallId,
    pub speaker: u8,
    /// The voice stored from this speaker, while it exists. It is the reference that finds the
    /// speaker in lines that number speakers apart.
    pub stored_voice: Option<VoiceEmbedding>,
}

/// Erases the voice vectors of each speaker from every stored `Diarization` line the ownership
/// rule gives its call, inside the caller's transaction, so the caller deletes the reference
/// voices in the same commit. `same_voice_in` picks, among the vectors of one model in a line,
/// the index of the reference's voice, or `None`; the speakers pipeline owns that rule. A
/// speaker with no reference voice changes nothing. A call that does not exist is skipped.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored body that is no call audio line,
/// [`crate::Error::Json`] when a line cannot be encoded, or [`crate::Error::Database`]. On any
/// error nothing is changed.
pub async fn redact_voice_vectors_in(
    connection: &mut PgConnection,
    voices: &[VoiceToErase],
    same_voice_in: impl Fn(&[f32], &[&[f32]]) -> Option<usize>,
) -> Result<VoiceRedaction> {
    let mut voices_by_call: BTreeMap<Uuid, Vec<&VoiceToErase>> = BTreeMap::new();
    for voice in voices {
        voices_by_call
            .entry(voice.call.as_uuid())
            .or_default()
            .push(voice);
    }
    // The call book lock keeps the ownership rule's answer fixed while lines are rewritten, and
    // a diarization line stored at the same moment waits for it and is stripped at intake.
    calls::lock(connection).await?;
    let mut erased_vectors = 0_u64;
    for (call, call_voices) in &voices_by_call {
        erased_vectors += redact_call(
            connection,
            CallId::from_uuid(*call),
            call_voices,
            &same_voice_in,
        )
        .await?;
    }
    Ok(VoiceRedaction { erased_vectors })
}

pub(super) fn voices_of(line: &CallAudioLine) -> &[VoiceEmbedding] {
    match line {
        CallAudioLine::Diarization { voices, .. } => voices,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => &[],
    }
}

async fn redact_call(
    connection: &mut PgConnection,
    call: CallId,
    voices: &[&VoiceToErase],
    same_voice_in: &impl Fn(&[f32], &[&[f32]]) -> Option<usize>,
) -> Result<u64> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM calls WHERE id = $1) AS "exists!""#,
        call.as_uuid(),
    )
    .fetch_one(&mut *connection)
    .await?;
    if !exists {
        return Ok(0);
    }
    let pin = naming_pin_in(connection, call).await?;
    let stored = owned_diarization_lines(connection, call).await?;
    let erased = erased_numbers(&stored, pin, voices, same_voice_in);
    let mut erased_vectors = 0_u64;
    for (diarization, numbers) in stored.into_iter().zip(erased) {
        let Some((redacted_line, erased_speakers)) = without_voices(diarization.line, &numbers)
        else {
            continue;
        };
        write_redacted(
            connection,
            diarization.observation,
            &redacted_line,
            &erased_speakers,
            RedactionCause::Forget,
        )
        .await?;
        erased_vectors += u64::try_from(erased_speakers.len()).unwrap_or(u64::MAX);
    }
    Ok(erased_vectors)
}

/// For each stored line, newest first, the speaker numbers that lose their vector.
fn erased_numbers(
    stored: &[OwnedLine],
    pin: NamingPin,
    voices: &[&VoiceToErase],
    same_voice_in: &impl Fn(&[f32], &[&[f32]]) -> Option<usize>,
) -> Vec<BTreeSet<u8>> {
    let mut erased = vec![BTreeSet::new(); stored.len()];
    // A pinned call whose pinned line moved away has no naming line; a saved voice still finds
    // its vectors.
    let naming_index = naming_position(
        stored.iter().map(|owned| {
            (
                ObservationId::from_uuid(owned.observation),
                &owned.line,
                owned.capture_started_at,
            )
        }),
        pin,
    );
    let naming = naming_index.and_then(|index| stored.get(index));
    for voice in voices {
        let in_naming = naming.and_then(|naming| {
            voices_of(&naming.line)
                .iter()
                .find(|held| held.speaker == voice.speaker)
        });
        let Some(reference) = voice.stored_voice.as_ref().or(in_naming) else {
            continue;
        };
        if voice.stored_voice.is_none()
            && let Some(naming_numbers) = naming_index.and_then(|index| erased.get_mut(index))
        {
            naming_numbers.insert(voice.speaker);
        }
        for (numbers, owned) in erased.iter_mut().zip(stored) {
            numbers.extend(same_voice_of(
                voices_of(&owned.line),
                reference,
                same_voice_in,
            ));
        }
    }
    erased
}

/// The speaker of `voices` that `same_voice_in` picks as the reference's voice, among the
/// vectors of the reference's model.
fn same_voice_of(
    voices: &[VoiceEmbedding],
    reference: &VoiceEmbedding,
    same_voice_in: &impl Fn(&[f32], &[&[f32]]) -> Option<usize>,
) -> Option<u8> {
    let candidates: Vec<&VoiceEmbedding> = voices
        .iter()
        .filter(|voice| voice.model == reference.model)
        .collect();
    let vectors: Vec<&[f32]> = candidates
        .iter()
        .map(|voice| voice.vector.as_slice())
        .collect();
    same_voice_in(&reference.vector, &vectors)
        .and_then(|index| candidates.get(index))
        .map(|voice| voice.speaker)
}

/// The line with the voice vectors of `speakers` removed, and the speaker numbers that lost
/// one. `None` when the line holds no vector of these speakers, so it must not be rewritten.
pub(super) fn without_voices(
    line: CallAudioLine,
    speakers: &BTreeSet<u8>,
) -> Option<(CallAudioLine, BTreeSet<u8>)> {
    match line {
        CallAudioLine::Diarization {
            call_key,
            stem,
            at,
            turns,
            mut voices,
        } => {
            let erased_speakers: BTreeSet<u8> = voices
                .iter()
                .map(|voice| voice.speaker)
                .filter(|speaker| speakers.contains(speaker))
                .collect();
            if erased_speakers.is_empty() {
                return None;
            }
            voices.retain(|voice| !erased_speakers.contains(&voice.speaker));
            let redacted_line = CallAudioLine::Diarization {
                call_key,
                stem,
                at,
                turns,
                voices,
            };
            Some((redacted_line, erased_speakers))
        }
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => None,
    }
}

/// Why a vector was erased: `observation_voice_redactions.cause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RedactionCause {
    /// A forget, directly or through the same-capture match at intake.
    Forget,
    /// The line is of another capture of a call that holds a forget (decision 89).
    OtherCapture,
}

impl RedactionCause {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Forget => "forget",
            Self::OtherCapture => "other_capture",
        }
    }
}

/// Replaces the observation's bytes, body and hash with the redacted line and records each
/// erased speaker with `cause`. The hash still covers the stored bytes, so the desktop's copy of the first
/// line, sent again, is a conflict and is never applied.
pub(super) async fn write_redacted(
    connection: &mut PgConnection,
    observation: Uuid,
    redacted_line: &CallAudioLine,
    erased_speakers: &BTreeSet<u8>,
    cause: RedactionCause,
) -> Result<()> {
    let raw = serde_json::to_vec(redacted_line)?;
    let body = serde_json::to_value(redacted_line)?;
    let sha256 = Sha256::digest(&raw).to_vec();
    sqlx::query!(
        "UPDATE observations SET raw = $2, body = $3, content_sha256 = $4 WHERE id = $1",
        observation,
        raw,
        body,
        sha256,
    )
    .execute(&mut *connection)
    .await?;
    for speaker in erased_speakers {
        sqlx::query!(
            "INSERT INTO observation_voice_redactions (observation_id, speaker, cause)
             VALUES ($1, $2, $3) ON CONFLICT (observation_id, speaker) DO NOTHING",
            observation,
            i16::from(*speaker),
            cause.as_str(),
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
