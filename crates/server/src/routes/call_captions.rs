//! `GET /calls/captions`: whether the call that owns a capture on the Mac has captions, which
//! decides whether the Mac transcribes the capture's audio (decision 151). A call with a caption
//! line gets no speech-to-text. A call without one is heard on the provider the settings name.
//!
//! The server knows the call's lines that reached it. The Mac knows what its outbox still holds,
//! so the Mac makes the final decision; this reply is the server's part. The reply carries no
//! content: a state and the provider name.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use jiff::Timestamp;
use lifefs_core::CallKey;
use lifefs_meetings::{CaptionPresence, caption_presence};
use lifefs_settings::TranscriptionProvider;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::api_error::{ApiError, ErrorCode, query_refused};
use crate::app::AppState;
use crate::call_port::{CaptureCall, call_failure};

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct CaptureParams {
    /// The Meet code or the huddle id the capture recorded.
    #[param(value_type = String)]
    pub call_key: CallKey,
    /// The wall time of the capture's last sample, as its `transcripts_complete` line says.
    pub capture_ended_at: Timestamp,
}

/// The server's part of the caption decision, and the engine a call without captions is heard on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct CallCaptionsReply {
    pub captions: CallCaptionState,
    /// `transcription.provider` in effect now. The Mac reads it at each run, so a change reaches
    /// a call that still waits.
    pub provider: TranscriptionProvider,
}

/// Whether the call that owns a capture has caption lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallCaptionState {
    /// The call holds at least one caption line. Final: stored lines are never removed.
    Captioned,
    /// The call ended for good and holds no caption line the server can read.
    Uncaptioned,
    /// No caption line yet, and the call may still get one: no call owns the capture yet, or
    /// the call is open, or it ended in a drop it can rejoin from.
    Unsettled,
}

/// Whether the call that owns a capture has captions. Device tokens open it.
#[utoipa::path(
    get,
    path = "/calls/captions",
    tag = "calls",
    security(("bearer" = [])),
    params(CaptureParams),
    responses(
        (status = 200, description = "The call has captions, has none for good, or may still get some", body = CallCaptionsReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 422, description = "The call key or the time is missing or does not parse", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn call_captions(
    State(app): State<AppState>,
    params: Result<Query<CaptureParams>, QueryRejection>,
) -> Result<Json<CallCaptionsReply>, ApiError> {
    let Query(params) = params.map_err(|rejection| query_refused(&rejection))?;
    let settings =
        app.settings.settings().await.map_err(|_error| {
            ApiError::new(ErrorCode::Internal, "The settings could not be read.")
        })?;
    let provider = settings.transcription.provider_in_effect();
    let capture_call = app
        .calls
        .capture_call(&params.call_key, params.capture_ended_at, Timestamp::now())
        .await
        .map_err(call_failure)?;
    Ok(Json(CallCaptionsReply {
        captions: captions_of(&capture_call),
        provider,
    }))
}

fn captions_of(capture_call: &CaptureCall) -> CallCaptionState {
    match capture_call {
        CaptureCall::NoCall => CallCaptionState::Unsettled,
        CaptureCall::Open { inputs } => match caption_presence(inputs) {
            CaptionPresence::Captioned => CallCaptionState::Captioned,
            CaptionPresence::Uncaptioned => CallCaptionState::Unsettled,
        },
        CaptureCall::EndedForGood { inputs } => match caption_presence(inputs) {
            CaptionPresence::Captioned => CallCaptionState::Captioned,
            CaptionPresence::Uncaptioned => CallCaptionState::Uncaptioned,
        },
    }
}
