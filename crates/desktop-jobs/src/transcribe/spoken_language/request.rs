//! One detection request of the spoken-language check: the pieces' audio, the call's clip
//! spend, and the reply.

use std::path::Path;

use lifefs_stt::{
    DEEPGRAM_MULTI_LANGUAGE, DeepgramProxy, ReplyCache, ReplyCacheKey, SpeechToText as _, SttError,
    read_tagged_words,
};
use serde::{Deserialize, Serialize};

use super::SAMPLES_PER_MS;
use super::clip_plan::{self, BUDGET_MS, ClipPiece};
use crate::error::DesktopJobError;
use crate::stems::StemWindow;
use crate::step_record::{REPLY_FOLDER_NAME, save_record, saved_record};

/// The clip audio the call's detection requests have sent, written before each request.
const SPEND_FILE_NAME: &str = "spoken-language-spend.json";

/// What the call's detection requests have sent so far.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct ClipSpend {
    clip_ms: u64,
}

/// Where one piece sits in the joined audio, in ms.
pub(super) struct PieceOffset {
    pub window: u32,
    pub from_ms: u64,
    pub to_ms: u64,
}

/// The pieces' samples in order, each followed by `GAP_MS` of silence, and where each sits.
/// Each piece is read from its stem window alone.
///
/// # Errors
///
/// `ClipPieceOutsideWindow` when a piece names no stem window of the call or runs past its
/// window: the plan came from the same windows, so that is a fault in this code.
pub(super) fn joined(
    pieces: &[ClipPiece],
    windows: &[StemWindow],
) -> Result<(Vec<i16>, Vec<PieceOffset>), DesktopJobError> {
    let mut audio = Vec::new();
    let mut offsets = Vec::new();
    let as_samples = |ms: u64| ms * SAMPLES_PER_MS;
    for piece in pieces {
        let outside = || DesktopJobError::ClipPieceOutsideWindow {
            window: piece.window,
        };
        let window = windows
            .iter()
            .find(|window| window.window == piece.window && window.stem == piece.stem)
            .ok_or_else(outside)?;
        let first = as_samples(piece.start_ms);
        let count = as_samples(piece.end_ms.saturating_sub(piece.start_ms));
        if first.saturating_add(count) > window.sample_count {
            return Err(outside());
        }
        let piece_samples = lifefs_stt::ogg_opus::read_stem_samples(
            &window.wav_path,
            window.start_sample + first,
            count,
        )?;
        let from_ms = u64::try_from(audio.len()).unwrap_or(u64::MAX) / SAMPLES_PER_MS;
        audio.extend_from_slice(&piece_samples);
        let to_ms = u64::try_from(audio.len()).unwrap_or(u64::MAX) / SAMPLES_PER_MS;
        audio.resize(
            audio.len() + usize::try_from(as_samples(clip_plan::GAP_MS)).unwrap_or(usize::MAX),
            0,
        );
        offsets.push(PieceOffset {
            window: piece.window,
            from_ms,
            to_ms,
        });
    }
    Ok((audio, offsets))
}

pub(super) fn window_at(offsets: &[PieceOffset], ms: u64) -> Option<u32> {
    offsets
        .iter()
        .find(|offset| offset.from_ms <= ms && ms < offset.to_ms)
        .map(|offset| offset.window)
}

/// How a detection request ended.
pub(super) enum Requested {
    Reply(serde_json::Value),
    BudgetSpent { spent_clip_ms: u64 },
    Failed(SttError),
}

/// The reply to `samples` in `multi`: a saved reply when one answers the same request, else a
/// request, unless the call's earlier requests spent the budget. The spend is written after the
/// request, for a reply and for a failure Deepgram may have heard the audio in; a failure before
/// any audio reached it spends nothing, so its retry still fits the budget. A run killed during
/// the request writes no spend.
pub(super) fn requested_reply(
    folder: &Path,
    deepgram: &DeepgramProxy,
    samples: &[i16],
    clip_ms: u64,
) -> Result<Requested, DesktopJobError> {
    let multi = deepgram.in_language(DEEPGRAM_MULTI_LANGUAGE);
    let key = ReplyCacheKey::of(&multi, samples);
    let cache = ReplyCache::at(folder.join(REPLY_FOLDER_NAME));
    if let Some(reply) = cache.saved(&key)?
        && read_tagged_words(&reply).is_ok()
    {
        return Ok(Requested::Reply(reply));
    }
    let spent_clip_ms =
        saved_record::<ClipSpend>(folder, SPEND_FILE_NAME)?.map_or(0, |spend| spend.clip_ms);
    // The first request of a call always goes out; a later one only when it fits the budget.
    if spent_clip_ms > 0 && spent_clip_ms.saturating_add(clip_ms) > BUDGET_MS {
        return Ok(Requested::BudgetSpent { spent_clip_ms });
    }
    let sent = multi.encode(samples).and_then(|audio| {
        let reply = multi.transcribe(&audio)?;
        // A reply saved unread would pass for a cache hit and fail every later run.
        read_tagged_words(&reply)?;
        Ok(reply)
    });
    let is_heard = match &sent {
        Ok(_) => true,
        Err(error) => may_have_heard(error),
    };
    if is_heard {
        let spend = ClipSpend {
            clip_ms: spent_clip_ms.saturating_add(clip_ms),
        };
        save_record(folder, SPEND_FILE_NAME, &spend)?;
    }
    let reply = match sent {
        Ok(reply) => reply,
        Err(error) => return Ok(Requested::Failed(error)),
    };
    cache.save(&key, &reply)?;
    Ok(Requested::Reply(reply))
}

pub(super) fn whole_ms(seconds: f64) -> u64 {
    let ms = (seconds * 1_000.0).round().max(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to zero or more above; a call is far shorter than 2^64 ms"
    )]
    let whole_ms = ms as u64;
    whole_ms
}

/// Whether Deepgram may have heard, and billed, the audio of a failed request: it answered with
/// a server error or a reply this app cannot read, or the reply did not come in time. A refusal
/// at the lifefs server, a local fault, or a network fault, which mostly means the lifefs server
/// is down, sent no audio on.
const fn may_have_heard(error: &SttError) -> bool {
    match error {
        SttError::ServerError { .. }
        | SttError::Timeout { .. }
        | SttError::UnreadableReply { .. } => true,
        SttError::DeviceToken { .. }
        | SttError::DeviceTokenRefused { .. }
        | SttError::ProviderKeyRefused { .. }
        | SttError::OutOfCredit { .. }
        | SttError::RequestRejected { .. }
        | SttError::ProviderKeyNotSet { .. }
        | SttError::ProviderTurnedOff { .. }
        | SttError::RateLimited { .. }
        | SttError::OverBudget { .. }
        | SttError::Network { .. }
        | SttError::ReadStem { .. }
        | SttError::Encode { .. } => false,
    }
}
