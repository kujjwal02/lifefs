//! The strip: a diarization line of a call that holds a forget loses the vectors of the speakers
//! erased from another line of the same capture, and a line of any other capture of the call
//! loses every vector (decision 89). It runs when a line is stored, and again on every line of
//! a call that a line moved into.

use std::collections::BTreeSet;

use lifefs_core::speaker::SpeakerTurn;
use lifefs_core::{CallAudioLine, CallId, ClosedSet, SourceKind};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{RedactionCause, voices_of, without_voices, write_redacted};
use crate::call_audio::{key_book, owned_diarization_lines, read_body, said_at};
use crate::{Error, Result};

/// Erases, from a diarization line just stored as `observation`, the vector of each speaker who
/// spoke mostly inside the turns of a speaker erased from another line of the same capture. The
/// erased voice is gone, so the speakers are matched by when they spoke, and a person the new
/// line splits in two loses both vectors. A line's time is its capture's end, and turn times
/// count from the capture's start, so only lines of one capture are compared. Speaker numbers
/// and turn times do not compare across captures, so a line of another capture of a call that
/// holds a forget keeps no vector at all (decision 89). Only rows a forget wrote count, so a line
/// this strip emptied never strips the forget's own capture.
///
/// # Errors
/// As [`super::redact_voice_vectors`].
pub(crate) async fn strip_redacted_in(
    connection: &mut PgConnection,
    observation: Uuid,
    line: &CallAudioLine,
) -> Result<()> {
    let book = key_book(connection, line.call_key().as_str()).await?;
    let Some(call) = book.owning_call(said_at(line)) else {
        return Ok(());
    };
    let rows = sqlx::query!(
        "SELECT r.speaker, o.raw FROM observation_voice_redactions r
         JOIN observations o ON o.id = r.observation_id
         WHERE o.source_id = $1 AND o.stream_key = $2 AND o.id <> $3 AND r.cause = $4",
        SourceKind::CallAudio.as_str(),
        line.call_key().as_str(),
        observation,
        RedactionCause::Forget.as_str(),
    )
    .fetch_all(&mut *connection)
    .await?;
    let new_turns = turns_of(line);
    let mut redacted = BTreeSet::new();
    for row in &rows {
        let redacted_line = read_body(&row.raw)?;
        if book.owning_call(said_at(&redacted_line)) != Some(call) {
            continue;
        }
        if said_at(&redacted_line) != said_at(line) {
            let every_speaker = voices_of(line).iter().map(|voice| voice.speaker).collect();
            return strip(
                connection,
                observation,
                line,
                &every_speaker,
                RedactionCause::OtherCapture,
            )
            .await;
        }
        let speaker = u8::try_from(row.speaker).map_err(|_| Error::Corrupt {
            field: "observation_voice_redactions.speaker",
        })?;
        let erased_turns = speaker_turns(turns_of(&redacted_line), speaker);
        redacted.extend(mostly_inside(new_turns, &erased_turns));
    }
    strip(
        connection,
        observation,
        line,
        &redacted,
        RedactionCause::Forget,
    )
    .await
}

/// Runs [`strip_redacted_in`] on every diarization line the ownership rule gives `call`: lines
/// that moved into the call, from a call book write or a capture edge, were stored before the
/// call held its forget, or brought the forget with them.
///
/// # Errors
/// As [`strip_redacted_in`].
pub(crate) async fn strip_call_in(connection: &mut PgConnection, call: CallId) -> Result<()> {
    for owned in owned_diarization_lines(connection, call).await? {
        strip_redacted_in(connection, owned.observation, &owned.line).await?;
    }
    Ok(())
}

async fn strip(
    connection: &mut PgConnection,
    observation: Uuid,
    line: &CallAudioLine,
    speakers: &BTreeSet<u8>,
    cause: RedactionCause,
) -> Result<()> {
    let Some((stripped_line, erased_speakers)) = without_voices(line.clone(), speakers) else {
        return Ok(());
    };
    write_redacted(
        connection,
        observation,
        &stripped_line,
        &erased_speakers,
        cause,
    )
    .await
}

fn turns_of(line: &CallAudioLine) -> &[SpeakerTurn] {
    match line {
        CallAudioLine::Diarization { turns, .. } => turns,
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

fn speaker_turns(turns: &[SpeakerTurn], speaker: u8) -> Vec<(u32, u32)> {
    let mut spans: Vec<(u32, u32)> = turns
        .iter()
        .filter(|turn| turn.speaker == speaker)
        .map(|turn| (turn.start_ms, turn.end_ms))
        .collect();
    spans.sort_unstable();
    spans
}

/// The speakers of `turns` who spoke more than half their time inside `spans`. A moment of
/// cross-talk is not enough to erase someone.
fn mostly_inside(turns: &[SpeakerTurn], spans: &[(u32, u32)]) -> Vec<u8> {
    let speakers: BTreeSet<u8> = turns.iter().map(|turn| turn.speaker).collect();
    speakers
        .into_iter()
        .filter(|speaker| {
            let own = speaker_turns(turns, *speaker);
            let spoken_ms: u64 = own
                .iter()
                .map(|(start, end)| u64::from(end.saturating_sub(*start)))
                .sum();
            overlap_ms(&own, spans) * 2 > spoken_ms
        })
        .collect()
}

/// The time two sorted span lists share. A span list of one speaker may overlap itself; the
/// sweep counts each shared moment once per pair, which is enough to rank speakers.
fn overlap_ms(first: &[(u32, u32)], second: &[(u32, u32)]) -> u64 {
    let (mut left, mut right, mut shared) = (0, 0, 0_u64);
    while let (Some(a), Some(b)) = (first.get(left), second.get(right)) {
        let start = a.0.max(b.0);
        let end = a.1.min(b.1);
        if end > start {
            shared += u64::from(end - start);
        }
        if a.1 <= b.1 {
            left += 1;
        } else {
            right += 1;
        }
    }
    shared
}
