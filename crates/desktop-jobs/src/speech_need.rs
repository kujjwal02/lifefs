//! Whether a call's audio gets speech-to-text (decision 151): only when the call has no caption
//! line at all. A call with captions keeps them as its transcript, gaps included.
//!
//! Captions reach the server through this Mac's outbox, and can arrive after the call ends. The
//! decision is final at the transcribe step, after the capture ended, once one of these holds:
//!
//! | Route pin from an older build | This Mac's outbox | Server says | Since the capture ended | Decision |
//! |---|---|---|---|---|
//! | present | any | any | any | `Transcribe`, `route_pinned_earlier` |
//! | absent | any | `captioned` | any | `CaptionsOnly` |
//! | absent | an unsent Meet or huddle row | `uncaptioned` or `unsettled` | any | wait for the outbox |
//! | absent | drained | `uncaptioned` | any | `Transcribe`, `no_captions` |
//! | absent | drained | `unsettled` | within `SETTLE_LIMIT` | wait for the server |
//! | absent | drained | `unsettled` | over `SETTLE_LIMIT` | `Transcribe`, `captions_never_settled` |
//!
//! An unsent caption row observed by the capture's end always means wait: transcribing past it
//! would give a captioned call a second transcript. Rows of a later call on this Mac are
//! observed after the capture ended, so a call that runs now holds no earlier call's wait. The outbox is read before the server is asked, so a row sent between the
//! two reads is on the server already. A folder whose route an older build pinned may hold
//! window lines already, so it is transcribed to its end, never closed with none.
//!
//! `decide` is the pure rule. A wait fails the run as `CaptionsUnsettled`, which asks again in
//! 2 min and spends no attempt; the other steps of the run still go ahead. The decision is
//! pinned in the call folder, so a rerun never mixes two answers in one transcript. The
//! provider is not pinned: each run takes the one the server names, so a provider the owner
//! changes reaches a call that still waits.
//!
//! Limits: captions still in the extension's storage are not counted, and the app shows a
//! captions wait with no reason.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::SourceKind;
use lifefs_outbox::Outbox;
use lifefs_settings::TranscriptionProvider;
use serde::{Deserialize, Serialize};

use crate::call_captions::{CallCaptionsClient, ServerCaptions};
use crate::error::DesktopJobError;
use crate::job::DesktopJobId;
use crate::language::CallSpeech;
use crate::queue::ClaimedJob;
use crate::stems::CaptureSpan;
use crate::step_record::{LANGUAGE_FILE_NAME, SPEECH_NEED_FILE_NAME, save_record, saved_record};

/// How long after the capture's end the job waits for the call's captions to settle. Past it, a
/// call with no caption line on the server is transcribed: its source lines may never arrive.
const SETTLE_LIMIT: SignedDuration = SignedDuration::from_hours(2);

/// The final decision for one call, as the call folder pins it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "need", rename_all = "snake_case")]
enum SpeechNeed {
    /// The call has caption lines: its audio gets no speech-to-text.
    CaptionsOnly,
    /// The call has none: its audio is heard on the provider the server names at each run.
    Transcribe { reason: TranscribeReason },
}

/// Why a call is transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TranscribeReason {
    /// The call ended for good with no caption line, and this Mac sent every caption row.
    NoCaptions,
    /// `SETTLE_LIMIT` passed with no caption line on the server and no unsent caption row.
    CaptionsNeverSettled,
    /// An older build pinned the call's route, and may have sent window lines already.
    RoutePinnedEarlier,
}

/// Whether an older build pinned the call's route before this decision existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EarlierRoute {
    Absent,
    Pinned,
}

/// Whether this Mac's outbox still holds Meet or huddle rows the server has not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutboxCaptions {
    Drained,
    Unsent,
}

/// Whether `SETTLE_LIMIT` has passed since the capture ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettleWait {
    Within,
    Spent,
}

/// What one ask gives: the final decision, or a wait for the captions to settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionDecision {
    Decided(SpeechNeed),
    WaitForServer,
    WaitForOutbox,
}

/// How the transcribe step treats the call's audio on this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallHearing {
    /// The captions are the call's transcript; no window is heard.
    CaptionsOnly,
    /// Every window is heard on `provider`, the one the server names on this run.
    Transcribe { provider: TranscriptionProvider },
}

/// The rule of the module's table. Pure.
const fn decide(
    earlier: EarlierRoute,
    outbox: OutboxCaptions,
    server: ServerCaptions,
    wait: SettleWait,
) -> CaptionDecision {
    const fn transcribe(reason: TranscribeReason) -> CaptionDecision {
        CaptionDecision::Decided(SpeechNeed::Transcribe { reason })
    }
    match (earlier, outbox, server, wait) {
        (EarlierRoute::Pinned, _, _, _) => transcribe(TranscribeReason::RoutePinnedEarlier),
        (EarlierRoute::Absent, _, ServerCaptions::Captioned, _) => {
            CaptionDecision::Decided(SpeechNeed::CaptionsOnly)
        }
        (
            EarlierRoute::Absent,
            OutboxCaptions::Unsent,
            ServerCaptions::Uncaptioned | ServerCaptions::Unsettled,
            _,
        ) => CaptionDecision::WaitForOutbox,
        (EarlierRoute::Absent, OutboxCaptions::Drained, ServerCaptions::Uncaptioned, _) => {
            transcribe(TranscribeReason::NoCaptions)
        }
        (
            EarlierRoute::Absent,
            OutboxCaptions::Drained,
            ServerCaptions::Unsettled,
            SettleWait::Within,
        ) => CaptionDecision::WaitForServer,
        (
            EarlierRoute::Absent,
            OutboxCaptions::Drained,
            ServerCaptions::Unsettled,
            SettleWait::Spent,
        ) => transcribe(TranscribeReason::CaptionsNeverSettled),
    }
}

/// How this run treats the call's audio: the decision pinned in the job's folder, or a new one
/// from this Mac's outbox and the server's answer at `now`, then pinned and logged. A call that
/// is transcribed takes the provider the server names on this run.
///
/// # Errors
///
/// `CaptionsUnsettled` while the decision waits, `CallCaptions`, `DeviceToken` or
/// `DeviceTokenRefused` when the server gives no answer, `Outbox` when the outbox does not
/// read, and `UnreadableRecord` or `WriteFile` for a pin.
pub(crate) fn call_hearing(
    job: &ClaimedJob,
    captions: &CallCaptionsClient,
    outbox: &Outbox,
    capture: &CaptureSpan,
    now: Timestamp,
) -> Result<CallHearing, DesktopJobError> {
    match saved_record::<SpeechNeed>(&job.folder, SPEECH_NEED_FILE_NAME)? {
        Some(SpeechNeed::CaptionsOnly) => return Ok(CallHearing::CaptionsOnly),
        Some(SpeechNeed::Transcribe { .. }) => {
            let provider = provider_now(job, captions, capture)?;
            return Ok(CallHearing::Transcribe { provider });
        }
        None => {}
    }
    let earlier = if saved_record::<CallSpeech>(&job.folder, LANGUAGE_FILE_NAME)?.is_some() {
        EarlierRoute::Pinned
    } else {
        EarlierRoute::Absent
    };
    // The outbox first: a caption row sent after this read is on the server when it is asked.
    let outbox_captions = outbox_captions(outbox, capture.ended_at)?;
    let answer = captions.ask(&job.call_key, capture.ended_at)?;
    let wait = if now.duration_since(capture.ended_at) > SETTLE_LIMIT {
        SettleWait::Spent
    } else {
        SettleWait::Within
    };
    let decision = decide(earlier, outbox_captions, answer.captions, wait);
    match decision {
        CaptionDecision::Decided(need) => {
            save_record(&job.folder, SPEECH_NEED_FILE_NAME, &need)?;
            let hearing = match need {
                SpeechNeed::CaptionsOnly => CallHearing::CaptionsOnly,
                SpeechNeed::Transcribe { .. } => CallHearing::Transcribe {
                    provider: answer.provider,
                },
            };
            log_decision(job.job_id, decision, hearing);
            Ok(hearing)
        }
        CaptionDecision::WaitForServer | CaptionDecision::WaitForOutbox => {
            log_wait(job.job_id, decision);
            Err(DesktopJobError::CaptionsUnsettled)
        }
    }
}

/// The provider the server names now, for a run whose decision is pinned already.
///
/// # Errors
///
/// `CallCaptions`, `DeviceToken` or `DeviceTokenRefused` when the server gives no answer.
pub(crate) fn provider_now(
    job: &ClaimedJob,
    captions: &CallCaptionsClient,
    capture: &CaptureSpan,
) -> Result<TranscriptionProvider, DesktopJobError> {
    Ok(captions.ask(&job.call_key, capture.ended_at)?.provider)
}

fn outbox_captions(
    outbox: &Outbox,
    capture_ended_at: Timestamp,
) -> Result<OutboxCaptions, DesktopJobError> {
    let is_unsent = outbox.holds_unsent_until(SourceKind::Meet, capture_ended_at)?
        || outbox.holds_unsent_until(SourceKind::SlackHuddle, capture_ended_at)?;
    Ok(if is_unsent {
        OutboxCaptions::Unsent
    } else {
        OutboxCaptions::Drained
    })
}

impl CaptionDecision {
    /// The registry's `stt.decision` value.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Decided(SpeechNeed::CaptionsOnly) => "captions_only",
            Self::Decided(SpeechNeed::Transcribe { reason }) => match reason {
                TranscribeReason::NoCaptions => "no_captions",
                TranscribeReason::CaptionsNeverSettled => "captions_never_settled",
                TranscribeReason::RoutePinnedEarlier => "route_pinned_earlier",
            },
            Self::WaitForServer => "wait_for_server",
            Self::WaitForOutbox => "wait_for_outbox",
        }
    }
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_decision(job_id: DesktopJobId, decision: CaptionDecision, hearing: CallHearing) {
    let provider = match hearing {
        CallHearing::CaptionsOnly => None,
        CallHearing::Transcribe { provider } => Some(provider.as_str()),
    };
    tracing::info!(
        job.id = job_id.as_i64(),
        stt.decision = decision.as_str(),
        stt.provider = provider,
        "the transcribe step decided whether the call's audio is heard"
    );
}

/// A captions wait's one line per look. The run's failure is not logged again.
fn log_wait(job_id: DesktopJobId, decision: CaptionDecision) {
    tracing::info!(
        job.id = job_id.as_i64(),
        stt.decision = decision.as_str(),
        "the transcribe step waits for the call's captions to settle"
    );
}
